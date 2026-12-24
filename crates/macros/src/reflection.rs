use super::*;

#[path = "values.rs"]
mod values;
use mlc_semantic::ast::builtins::{is_meta_intrinsic, is_type_predicate};
pub(super) use values::{Evaluator, MacroArgs, MacroValue};

pub(super) struct Reflection {
    pub(super) type_parameter: String,
    pub(super) receiver_type: Spanned<TempType>,
    pub(super) fields: Option<Vec<std::rc::Rc<TempUnitMember>>>,
    pub(super) binding_span: Span,
    pub(super) generics: Vec<TempGenericParam>,
}

impl Expander<'_> {
    pub(super) fn meta_operand(
        &self,
        argument: &Spanned<TempExpr>,
        constants: &HashMap<String, Spanned<TempExpr>>,
        owner: usize,
        operation: &str,
        allow_type: bool,
    ) -> Result<(Spanned<TempExpr>, Option<usize>), String> {
        let evaluator = self.macro_evaluator(constants, owner);
        let value = evaluator.evaluate(argument, 0)?;
        let field = match value {
            MacroValue::Arg(field) if !allow_type => field,
            MacroValue::Type(field) if allow_type => field,
            other => {
                if let Some((
                    _,
                    MacroArgs::Variadic {
                        caller, arguments, ..
                    },
                )) = &self.pack
                    && let TempExpr::Path(path) = &argument.0
                    && let [name] = path.segments.as_slice()
                    && arguments.contains(name)
                {
                    return Ok((argument.clone(), Some(*caller)));
                }
                return Err(other.expected(
                    if allow_type {
                        "std::meta::Type"
                    } else {
                        "std::meta::Arg"
                    },
                    operation,
                ));
            }
        };
        let at = self
            .reflection
            .as_ref()
            .expect("reflected field has a receiver")
            .binding_span;
        Ok((
            (
                TempExpr::Member {
                    generics: vec![],
                    base: Box::new(expr("self", at)),
                    indirect: true,
                    name: field.name.clone(),
                    name_span: at,
                },
                at,
            ),
            None,
        ))
    }
    fn expand_type_arguments(
        &self,
        args: &mut Vec<Spanned<TempType>>,
        constants: &HashMap<String, Spanned<TempExpr>>,
        owner: usize,
    ) -> Result<(), String> {
        let mut index = 0;
        while index < args.len() {
            let (ty, span) = &args[index];
            match ty {
                TempType::Path(path)
                    if self
                        .pack
                        .as_ref()
                        .is_some_and(|(name, _)| path.segments.as_slice() == [name.as_str()]) =>
                {
                    let name = &path.segments[0];
                    return Err(format!(
                        "Use `{name}.types` instead of `{name}` in a type argument list"
                    ));
                }
                TempType::ConstArgument(expr)
                    if matches!(expr.as_ref(),
                    TempExpr::Member { name, indirect:false, .. } if name == "types") =>
                {
                    let value = self
                        .macro_evaluator(constants, owner)
                        .evaluate(&((**expr).clone(), *span), 0)?;
                    let MacroValue::Types(types) = value else {
                        return Err(value.expected("std::meta::Types", "type argument expansion"));
                    };
                    let count = types.len();
                    args.splice(index..=index, types);
                    index += count;
                }
                _ => {
                    self.expand_type_metadata(&mut args[index], constants, owner)?;
                    index += 1;
                }
            }
        }
        Ok(())
    }

    pub(super) fn expand_type_metadata(
        &self,
        ty: &mut Spanned<TempType>,
        constants: &HashMap<String, Spanned<TempExpr>>,
        owner: usize,
    ) -> Result<(), String> {
        match &mut ty.0 {
            TempType::ConstArgument(expression) => {
                // Fold counts supplied by macro metadata for an ordinary generic call.
                let value = self
                    .macro_evaluator(constants, owner)
                    .evaluate(&((**expression).clone(), ty.1), 0);
                if let Ok(MacroValue::Count(count)) = value {
                    **expression = TempExpr::Literal {
                        kind: TempLiteralKind::Integer,
                        text: count.to_string(),
                    };
                }
            }
            TempType::MetaArray { element, length } => {
                self.expand_type_metadata(element, constants, owner)?;
                let span = length.1;
                let expression = match &length.0 {
                    TempArrayLength::Path(path) => TempExpr::Path(path.clone()),
                    TempArrayLength::Member(path, name) => TempExpr::Member {
                        generics: vec![],
                        base: Box::new((TempExpr::Path(path.clone()), span)),
                        indirect: false,
                        name: name.clone(),
                        name_span: span,
                    },
                    TempArrayLength::Call(path, argument) => TempExpr::Call {
                        callee: TempCallee::Expr(Box::new((TempExpr::Path(path.clone()), span))),
                        args: vec![(TempExpr::Path(argument.clone()), span)],
                    },
                };
                let length = match self
                    .macro_evaluator(constants, owner)
                    .array_length(&(expression, span))
                {
                    Ok(length) => length,
                    // A plain name may be a generic constant bound during type checking.
                    Err(_) if matches!(&length.0, TempArrayLength::Path(path) if path.segments.len() == 1 && !constants.contains_key(&path.segments[0])) =>
                    {
                        return Ok(());
                    }
                    Err(error) => return Err(error),
                };
                ty.0 = TempType::Array {
                    element: element.clone(),
                    length,
                };
            }
            TempType::Associated(_, inner)
            | TempType::Projection(inner, _)
            | TempType::Reference { inner, .. }
            | TempType::Resource { inner }
            | TempType::Array { element: inner, .. } => {
                self.expand_type_metadata(inner, constants, owner)?
            }
            TempType::Generic { args, .. } => {
                self.expand_type_arguments(args, constants, owner)?;
            }
            TempType::Function {
                params, returns, ..
            } => {
                for param in params {
                    self.expand_type_metadata(param, constants, owner)?;
                }
                if let Some(returns) = returns {
                    self.expand_type_metadata(returns, constants, owner)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn reflect_statement(
        &mut self,
        statement: &mut TempStmt,
        span: Span,
        owner: usize,
        constants: &HashMap<String, Spanned<TempExpr>>,
        depth: usize,
    ) -> Result<bool, String> {
        if self.reflection.is_none() && self.call_site.is_none() && self.pack.is_none() {
            return Ok(false);
        };
        match statement {
            TempStmt::MacroFor {
                binding,
                sequence,
                scope,
            } => {
                let value = self
                    .macro_evaluator(constants, owner)
                    .evaluate(sequence, 0)
                    .map_err(|error| {
                        format!("{error}\n  at {}", self.location(owner, sequence.1))
                    })?;
                if depth >= 64 {
                    return Err("Macro expansion exceeded 64 nested loops".into());
                }
                let elements: Vec<_> = match value {
                    MacroValue::Args(MacroArgs::Variadic { arguments, .. }) => {
                        let mut statements = Vec::with_capacity(arguments.len());
                        for name in arguments.iter() {
                            let mut body = scope.clone();
                            substitute_scope(
                                &mut body,
                                &HashMap::from([(binding.0.clone(), name.clone())]),
                            );
                            self.scope(&mut body, owner, constants, depth + 1)?;
                            statements.push((TempStmt::Anonymous(body), span));
                        }
                        *statement = TempStmt::Anonymous(TempScope {
                            origin: None,
                            statements,
                        });
                        return Ok(true);
                    }
                    MacroValue::Args(MacroArgs::Reflected(fields)) => {
                        fields.into_iter().map(MacroValue::Arg).collect()
                    }
                    MacroValue::Types(types) => {
                        types.into_iter().map(MacroValue::ConcreteType).collect()
                    }
                    MacroValue::Values(values) => {
                        values.into_iter().map(MacroValue::Value).collect()
                    }
                    value => {
                        if let Some(reflection) = &self.reflection
                            && matches!(value, MacroValue::Runtime)
                            && matches!(
                                &sequence.0,
                                TempExpr::Call {
                                    callee: TempCallee::GenericPath { .. },
                                    ..
                                }
                            )
                        {
                            reflection.check_type_call(sequence, "members_of").map_err(
                                |error| {
                                    format!("{error}\n  at {}", self.location(owner, sequence.1))
                                },
                            )?;
                        }
                        return Err(value.expected("a compile-time sequence", "static for"));
                    }
                };
                let mut statements = Vec::with_capacity(elements.len());
                for element in elements {
                    let previous = self.loop_values.insert(binding.0.clone(), element);
                    let mut body = scope.clone();
                    let result = self.scope(&mut body, owner, constants, depth + 1);
                    match previous {
                        Some(previous) => {
                            self.loop_values.insert(binding.0.clone(), previous);
                        }
                        None => {
                            self.loop_values.remove(&binding.0);
                        }
                    }
                    result?;
                    statements.push((TempStmt::Anonymous(body), span));
                }
                *statement = TempStmt::Anonymous(TempScope {
                    origin: None,
                    statements,
                });
                return Ok(true);
            }
            TempStmt::Variable(variable) => {
                if let Some(ty) = &mut variable.ty {
                    if let Some(reflection) = &self.reflection {
                        reflection.substitute_type(ty);
                    }
                }
            }
            TempStmt::VariantMatch { branches, .. } => {
                for (ty, _) in branches {
                    if let Some(ty) = ty {
                        if let Some(reflection) = &self.reflection {
                            reflection.substitute_type(ty);
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(false)
    }

    pub(super) fn reflect_expression(
        &self,
        node: &mut Spanned<TempExpr>,
        constants: &HashMap<String, Spanned<TempExpr>>,
        owner: usize,
    ) -> Result<(), String> {
        if matches!(node.0, TempExpr::Member { .. } | TempExpr::Binary { .. }) {
            match self.macro_evaluator(constants, owner).evaluate(node, 0)? {
                MacroValue::Count(count) => {
                    node.0 = args_count(count, node.1);
                    return Ok(());
                }
                MacroValue::Bool(value) => {
                    node.0 = TempExpr::Literal {
                        kind: TempLiteralKind::Boolean,
                        text: value.to_string(),
                    };
                    return Ok(());
                }
                _ => {}
            }
        }
        match &mut node.0 {
            TempExpr::MacroMember {
                base,
                indirect,
                binding,
            } => {
                self.reflection
                    .as_ref()
                    .ok_or("std::meta::replace is only valid in a type-bound macro")?;
                if !*indirect
                    || !matches!(&base.0, TempExpr::Path(path) if path.segments == ["self"])
                {
                    return Err("A reflected field must be accessed through self->".into());
                }
                let value = self
                    .macro_evaluator(constants, owner)
                    .evaluate(binding, 0)?;
                let (MacroValue::Str(name) | MacroValue::Name(name)) = value else {
                    return Err(
                        value.expected("std::meta::Name or const str", "std::meta::replace")
                    );
                };
                node.0 = TempExpr::Member {
                    generics: vec![],
                    base: base.clone(),
                    indirect: true,
                    name,
                    name_span: binding.1,
                };
            }
            TempExpr::Call { callee, args } => {
                match callee {
                    TempCallee::GenericPath { args, .. } => {
                        self.expand_type_arguments(args, constants, owner)?
                    }
                    TempCallee::Associated { owner: ty, .. } => {
                        self.expand_type_metadata(ty, constants, owner)?
                    }
                    _ => {}
                }
                if let Some(operation @ ("insert" | "value_check")) = intrinsic(callee) {
                    let evaluator = self.macro_evaluator(constants, owner);
                    let (target, literal) = match (&*callee, args.as_slice()) {
                        (TempCallee::GenericPath { .. }, [literal]) => {
                            (evaluator.query_type(callee, &[], 0)?, literal.clone())
                        }
                        (TempCallee::Expr(_), [target, literal]) => {
                            (evaluator.type_value(target, 0)?, literal.clone())
                        }
                        _ => {
                            return Err(format!(
                                "std::meta::{operation} expects a type and a literal"
                            ));
                        }
                    };
                    let literal = match evaluator.evaluate(&literal, 0)? {
                        MacroValue::Literal(literal) => literal,
                        MacroValue::Value(value) => value.literal,
                        _ => literal,
                    };
                    node.0 = TempExpr::MacroLiteral {
                        target: Box::new(target),
                        literal: Box::new(literal),
                        check_only: operation == "value_check",
                    };
                    return Ok(());
                }
                if intrinsic(callee) == Some("auto_call") {
                    let [receiver, method] = args.as_slice() else {
                        return Err("std::meta::auto_call expects an Arg and a method name".into());
                    };
                    let TempExpr::Path(method) = &method.0 else {
                        return Err("std::meta::auto_call expects a method name".into());
                    };
                    let [method] = method.segments.as_slice() else {
                        return Err(
                            "std::meta::auto_call expects an unqualified method name".into()
                        );
                    };
                    let (value, argument_owner) = self.meta_operand(
                        receiver,
                        constants,
                        owner,
                        "std::meta::auto_call",
                        false,
                    )?;
                    node.0 = TempExpr::MacroAutoCall {
                        value: Box::new(value),
                        method: method.clone(),
                        argument_owner,
                    };
                    return Ok(());
                }
                if let Some(operation @ ("require_check" | "require_ref_check")) = intrinsic(callee)
                {
                    let [value, requirement] = args.as_slice() else {
                        return Err("require_check expects Type and Generic".into());
                    };
                    let evaluator = self.macro_evaluator(constants, owner);
                    node.0 = TempExpr::MacroRequire {
                        value: Box::new(
                            self.meta_operand(value, constants, owner, operation, true)?
                                .0,
                        ),
                        requirement: evaluator.requirement(requirement)?,
                        allow_reference: operation == "require_ref_check",
                    };
                    return Ok(());
                }
                if intrinsic(callee) == Some("contain")
                    && (self.reflection.is_some() || self.pack.is_some())
                {
                    let [left, right] = args.as_slice() else {
                        return Err("contain expects two generic constraints".into());
                    };
                    let evaluator = self.macro_evaluator(constants, owner);
                    node.0 = TempExpr::MacroContain {
                        left: evaluator.requirement(left)?,
                        right: evaluator.requirement(right)?,
                    };
                    return Ok(());
                }
                if let Some(name) = intrinsic(callee) {
                    if name == "replace" {
                        let [argument] = args.as_slice() else {
                            return Err("std::meta::replace expects one literal expression".into());
                        };
                        let value = self
                            .macro_evaluator(constants, owner)
                            .evaluate(argument, 0)?;
                        let MacroValue::Literal(literal) = value else {
                            return Err(value.expected("a reflected literal", "std::meta::replace"));
                        };
                        node.0 = literal.0;
                        return Ok(());
                    }
                    if is_type_predicate(name) && self.reflection.is_none() && self.pack.is_none() {
                        return Err(format!("std::meta::{name} requires macro expansion"));
                    }
                    if !matches!(name, "str" | "type_name") && !is_type_predicate(name) {
                        return Err(format!("std::meta::{name} cannot be used here"));
                    }
                    let value = self.macro_evaluator(constants, owner).evaluate(
                        &(
                            TempExpr::Call {
                                callee: callee.clone(),
                                args: args.clone(),
                            },
                            node.1,
                        ),
                        0,
                    )?;
                    node.0 = match value {
                        MacroValue::Str(text) => TempExpr::Literal {
                            kind: TempLiteralKind::String,
                            text: serde_json::to_string(&text)
                                .map_err(|error| error.to_string())?,
                        },
                        MacroValue::Bool(value) => TempExpr::Literal {
                            kind: TempLiteralKind::Boolean,
                            text: value.to_string(),
                        },
                        _ => {
                            return Err(
                                "Macro metadata cannot be used as a runtime expression".into()
                            );
                        }
                    };
                } else if let Some(reflection) = &self.reflection {
                    match callee {
                        TempCallee::GenericPath { args, .. } => {
                            for ty in args {
                                reflection.substitute_type(ty);
                            }
                        }
                        TempCallee::Associated { owner, .. } => reflection.substitute_type(owner),
                        _ => {}
                    }
                }
            }
            TempExpr::Member { generics, .. } => {
                self.expand_type_arguments(generics, constants, owner)?;
            }
            TempExpr::MacroCall { generics, .. } => {
                self.expand_type_arguments(generics, constants, owner)?;
                if let Some(reflection) = &self.reflection {
                    for ty in generics {
                        reflection.substitute_type(ty);
                    }
                }
            }
            TempExpr::Init {
                target: Some(target),
                ..
            } => {
                self.expand_type_metadata(target, constants, owner)?;
                if let Some(reflection) = &self.reflection {
                    reflection.substitute_type(target);
                }
            }
            _ => {}
        }
        Ok(())
    }
}

impl Reflection {
    fn requirement(&self, field: &TempUnitMember) -> Option<TempPath> {
        let TempType::Path(path) = &field.ty.0 else {
            return None;
        };
        let [name] = path.segments.as_slice() else {
            return None;
        };
        self.generics
            .iter()
            .find(|param| param.name == *name)?
            .constraint
            .as_ref()
            .map(|(path, _)| path.clone())
    }
    fn check_type_call(&self, expression: &Spanned<TempExpr>, name: &str) -> Result<(), String> {
        let expression = match &expression.0 {
            TempExpr::Group(inner) => return self.check_type_call(inner, name),
            expression => expression,
        };
        if let TempExpr::Call {
            callee: TempCallee::GenericPath { path, args },
            args: values,
        } = expression
        {
            if path.segments != ["std", "meta", name]
                && !matches!(path.segments.as_slice(), [std, module, operation]
                    if std == "std" && module == "meta" && matches!(operation.as_str(), "members_of" | "type_name" | "assert"))
            {
                return Err(format!(
                    "Reflection function not found: {}",
                    path.segments.join("::")
                ));
            }
            if path.segments == ["std", "meta", name]
                && values.is_empty()
                && matches!(args.as_slice(), [(TempType::Path(path), _)] if path.segments == [self.type_parameter.as_str()])
            {
                return Ok(());
            }
        }
        Err(format!(
            "Expected std::meta::{name}<{}>(), found {}",
            self.type_parameter,
            expression.dump()
        ))
    }

    pub(super) fn substitute_type(&self, ty: &mut Spanned<TempType>) {
        substitute_type(ty, &|name| {
            (name == self.type_parameter).then_some(&self.receiver_type.0)
        });
    }
}

fn substitute_type<'a>(ty: &mut Spanned<TempType>, lookup: &impl Fn(&str) -> Option<&'a TempType>) {
    match &mut ty.0 {
        TempType::Path(path) => {
            if let [name] = path.segments.as_slice()
                && let Some(replacement) = lookup(name)
            {
                ty.0 = replacement.clone();
            }
        }
        TempType::Associated(_, inner)
        | TempType::Reference { inner, .. }
        | TempType::Resource { inner }
        | TempType::Array { element: inner, .. }
        | TempType::MetaArray { element: inner, .. } => substitute_type(inner, lookup),
        TempType::Generic { args, .. } => {
            for arg in args {
                substitute_type(arg, lookup);
            }
        }
        TempType::Function {
            params, returns, ..
        } => {
            for param in params {
                substitute_type(param, lookup);
            }
            if let Some(returns) = returns {
                substitute_type(returns, lookup);
            }
        }
        _ => {}
    }
}

pub(super) fn intrinsic(callee: &TempCallee) -> Option<&str> {
    let path = match callee {
        TempCallee::Expr(expression) => match &expression.0 {
            TempExpr::Path(path) => path,
            _ => return None,
        },
        TempCallee::GenericPath { path, .. } => path,
        _ => return None,
    };
    match path.segments.as_slice() {
        [std, module, name] if std == "std" && module == "meta" && is_meta_intrinsic(name) => {
            Some(name)
        }
        _ => None,
    }
}
