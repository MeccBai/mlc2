use super::*;

#[path = "values.rs"]
mod values;
pub(super) use values::{Evaluator, MacroArgs, MacroValue};

pub(super) struct Reflection {
    pub(super) type_parameter: String,
    pub(super) receiver_type: Spanned<TempType>,
    pub(super) type_name: String,
    pub(super) fields: Option<Vec<std::rc::Rc<TempUnitMember>>>,
    pub(super) members: HashMap<String, std::rc::Rc<TempUnitMember>>,
    pub(super) binding_span: Span,
    pub(super) generics: Vec<TempGenericParam>,
}

impl Expander<'_> {
    pub(super) fn expand_array_lengths(
        &self,
        ty: &mut Spanned<TempType>,
        constants: &HashMap<String, Spanned<TempExpr>>,
        owner: usize,
    ) -> Result<(), String> {
        match &mut ty.0 {
            TempType::MetaArray { element, length } => {
                self.expand_array_lengths(element, constants, owner)?;
                let span = length.1;
                let expression = match &length.0 {
                    TempArrayLength::Path(path) => TempExpr::Path(path.clone()),
                    TempArrayLength::Member(path, name) => TempExpr::Member {
                        base: Box::new((TempExpr::Path(path.clone()), span)),
                        indirect: false, name: name.clone(), name_span: span,
                    },
                    TempArrayLength::Call(path, argument) => TempExpr::Call {
                        callee: TempCallee::Expr(Box::new((TempExpr::Path(path.clone()), span))),
                        args: vec![(TempExpr::Path(argument.clone()), span)],
                    },
                };
                let length = self.macro_evaluator(constants, owner)
                    .array_length(&(expression, span))?;
                ty.0 = TempType::Array { element: element.clone(), length };
            }
            TempType::Reference { inner, .. } | TempType::Resource { inner }
            | TempType::Array { element: inner, .. } => self.expand_array_lengths(inner, constants, owner)?,
            TempType::Generic { args, .. } => {
                for arg in args { self.expand_array_lengths(arg, constants, owner)?; }
            }
            TempType::Function { params, returns, .. } => {
                for param in params { self.expand_array_lengths(param, constants, owner)?; }
                if let Some(returns) = returns { self.expand_array_lengths(returns, constants, owner)?; }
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
        let Some(reflection) = &self.reflection else {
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
                let MacroValue::Args(MacroArgs::Reflected(fields)) = value else {
                    if matches!(value, MacroValue::Runtime)
                        && matches!(
                            &sequence.0,
                            TempExpr::Call {
                                callee: TempCallee::GenericPath { .. },
                                ..
                            }
                        )
                    {
                        reflection
                            .check_type_call(sequence, "members_of")
                            .map_err(|error| {
                                format!("{error}\n  at {}", self.location(owner, sequence.1))
                            })?;
                    }
                    return Err(value.expected("std::meta::Args", "static for"));
                };
                if depth >= 64 {
                    return Err("Macro expansion exceeded 64 nested loops".into());
                }
                let binding = binding.0.clone();
                let mut statements = Vec::with_capacity(fields.len());
                for field in fields {
                    let previous = self
                        .reflection
                        .as_mut()
                        .unwrap()
                        .members
                        .insert(binding.clone(), field);
                    let mut body = scope.clone();
                    self.scope(&mut body, owner, constants, depth + 1)?;
                    let members = &mut self.reflection.as_mut().unwrap().members;
                    match previous {
                        Some(previous) => {
                            members.insert(binding.clone(), previous);
                        }
                        None => {
                            members.remove(&binding);
                        }
                    }
                    statements.push((TempStmt::Anonymous(body), span));
                }
                *statement = TempStmt::Anonymous(TempScope { statements });
                return Ok(true);
            }
            TempStmt::Variable(variable) => {
                if let Some(ty) = &mut variable.ty {
                    reflection.substitute_type(ty);
                }
            }
            TempStmt::VariantMatch { branches, .. } => {
                for (ty, _) in branches {
                    if let Some(ty) = ty {
                        reflection.substitute_type(ty);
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
                let reflection = self
                    .reflection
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
                    base: base.clone(),
                    indirect: true,
                    name,
                    name_span: binding.1,
                };
            }
            TempExpr::Call { callee, args } => {
                if let TempCallee::GenericPath { args, .. } = callee {
                    for ty in args {
                        self.expand_array_lengths(ty, constants, owner)?;
                    }
                }
                if let Some(operation @ ("insert" | "value_check")) = intrinsic(callee) {
                    let evaluator = self.macro_evaluator(constants, owner);
                    let (target, literal) = match (&*callee, args.as_slice()) {
                        (TempCallee::GenericPath { .. }, [literal]) => (evaluator.query_type(callee, &[], 0)?, literal.clone()),
                        (TempCallee::Expr(_), [target, literal]) => (evaluator.type_value(target, 0)?, literal.clone()),
                        _ => return Err(format!("std::meta::{operation} expects a type and a literal")),
                    };
                    let literal = match evaluator.evaluate(&literal, 0)? {
                        MacroValue::Literal(literal) => literal,
                        MacroValue::Value(value) => value.literal,
                        _ => literal,
                    };
                    node.0 = TempExpr::MacroLiteral { target: Box::new(target), literal: Box::new(literal), check_only: operation == "value_check" };
                    return Ok(());
                }
                if intrinsic(callee) == Some("require_check") {
                    let [value, requirement] = args.as_slice() else { return Err("require_check expects Type and Generic".into()); };
                    let evaluator = self.macro_evaluator(constants, owner);
                    let value = evaluator.evaluate(value, 0)?;
                    let MacroValue::Type(field) = value else { return Err(value.expected("std::meta::Type", "std::meta::require_check")); };
                    let at = self.reflection.as_ref().ok_or("require_check requires a reflected field type")?.binding_span;
                    node.0 = TempExpr::MacroRequire {
                        value: Box::new((TempExpr::Member { base: Box::new(expr("self", at)), indirect: true, name: field.name.clone(), name_span: at }, at)),
                        requirement: evaluator.requirement(requirement)?,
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
                    if !matches!(name, "str" | "type_name") { return Err(format!("std::meta::{name} cannot be used here")); }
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
                    let MacroValue::Str(text) = value else {
                        return Err("Macro metadata cannot be used as a runtime expression".into());
                    };
                    node.0 = TempExpr::Literal {
                        kind: TempLiteralKind::String,
                        text: serde_json::to_string(&text).map_err(|error| error.to_string())?,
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
            TempExpr::Init {
                target: Some(target),
                ..
            } => {
                self.expand_array_lengths(target, constants, owner)?;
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
        match &mut ty.0 {
            TempType::Path(path) if path.segments == [self.type_parameter.as_str()] => {
                ty.0 = self.receiver_type.0.clone();
            }
            TempType::Reference { inner, .. }
            | TempType::Resource { inner }
            | TempType::Array { element: inner, .. } => {
                self.substitute_type(inner);
            }
            TempType::Generic { args, .. } => {
                for arg in args {
                    self.substitute_type(arg);
                }
            }
            TempType::Function {
                params, returns, ..
            } => {
                for param in params {
                    self.substitute_type(param);
                }
                if let Some(returns) = returns {
                    self.substitute_type(returns);
                }
            }
            _ => {}
        }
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
        [std, module, name]
            if std == "std"
                && module == "meta"
                && matches!(
                    name.as_str(),
                    "str"
                        | "name"
                        | "type_name"
                        | "members_of" | "options_of" | "insert" | "value_check"
                        | "assert"
                        | "require_check"
                        | "contain"
                ) =>
        {
            Some(name)
        }
        _ => None,
    }
}
