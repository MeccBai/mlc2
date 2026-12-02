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
}

impl Expander<'_> {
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
                    .macro_evaluator(constants)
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
            TempStmt::Expression(expression) => {
                if let TempExpr::Call { callee, args } = &expression.0 {
                    if intrinsic(callee) == Some("assert") {
                        let [member, requirement] = args.as_slice() else {
                            return Err(
                                "std::meta::assert requires a field and a named constraint".into(),
                            );
                        };
                        let value = self.macro_evaluator(constants).evaluate(member, 0)?;
                        let MacroValue::Type(field) = value else {
                            return Err(value.expected("std::meta::Type", "std::meta::assert"));
                        };
                        let field = field.name.clone();
                        let TempExpr::Path(requirement) = &requirement.0 else {
                            return Err("std::meta::assert requires a named constraint".into());
                        };
                        let location = reflection.binding_span;
                        *statement = TempStmt::MacroAssert {
                            value: (
                                TempExpr::Member {
                                    base: Box::new(expr("self", location)),
                                    indirect: true,
                                    name: field.clone(),
                                    name_span: location,
                                },
                                location,
                            ),
                            field,
                            requirement: requirement.clone(),
                            expansion: self.location(owner, span),
                        };
                    }
                }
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
    ) -> Result<(), String> {
        if matches!(node.0, TempExpr::Member { .. }) {
            if let MacroValue::Count(count) = self.macro_evaluator(constants).evaluate(node, 0)? {
                node.0 = args_count(count, node.1);
                return Ok(());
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
                let value = self.macro_evaluator(constants).evaluate(binding, 0)?;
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
                if let Some(name) = intrinsic(callee) {
                    let reflection = self
                        .reflection
                        .as_ref()
                        .ok_or("std::meta reflection is only valid in a type-bound macro")?;
                    if name == "type_name" {
                        reflection.check_type_call(
                            &(
                                TempExpr::Call {
                                    callee: callee.clone(),
                                    args: args.clone(),
                                },
                                node.1,
                            ),
                            "type_name",
                        )?;
                        node.0 = TempExpr::Literal {
                            kind: TempLiteralKind::String,
                            text: serde_json::to_string(&reflection.type_name)
                                .map_err(|error| error.to_string())?,
                        };
                        return Ok(());
                    }
                    if name != "str" {
                        return Err(format!("std::meta::{name} cannot be used here"));
                    }
                    let value = self.macro_evaluator(constants).evaluate(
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

fn intrinsic(callee: &TempCallee) -> Option<&str> {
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
                    "str" | "name" | "type_name" | "members_of" | "assert"
                ) =>
        {
            Some(name)
        }
        _ => None,
    }
}
