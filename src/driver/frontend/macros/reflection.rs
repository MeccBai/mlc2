use super::*;

pub(super) struct Reflection {
    pub(super) type_parameter: String,
    pub(super) receiver_type: Spanned<TempType>,
    pub(super) type_name: String,
    pub(super) fields: Option<Vec<String>>,
    pub(super) members: HashMap<String, String>,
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
        let Some(reflection) = &mut self.reflection else {
            return Ok(false);
        };
        match statement {
            TempStmt::MacroFor {
                binding,
                sequence,
                scope,
            } => {
                reflection.check_type_call(sequence, "members_of")?;
                if depth >= 64 {
                    return Err("Macro expansion exceeded 64 nested loops".into());
                }
                let fields = reflection.fields.clone().ok_or_else(|| {
                    format!(
                        "std::macro::members_of requires a Unit, found {}",
                        reflection.type_name
                    )
                })?;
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
                                "std::macro::assert requires a field and a named constraint".into(),
                            );
                        };
                        let field = reflection.member(member)?.to_owned();
                        let TempExpr::Path(requirement) = &requirement.0 else {
                            return Err("std::macro::assert requires a named constraint".into());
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

    pub(super) fn reflect_expression(&self, node: &mut Spanned<TempExpr>) -> Result<(), String> {
        match &mut node.0 {
            TempExpr::MacroMember {
                base,
                indirect,
                binding,
            } => {
                let reflection = self
                    .reflection
                    .as_ref()
                    .ok_or("std::macro::replace is only valid in a type-bound macro")?;
                if !*indirect
                    || !matches!(&base.0, TempExpr::Path(path) if path.segments == ["self"])
                {
                    return Err("A reflected field must be accessed through self->".into());
                }
                let name = reflection
                    .members
                    .get(&binding.0)
                    .cloned()
                    .ok_or_else(|| format!("Unknown reflected field binding {}", binding.0))?;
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
                        .ok_or("std::macro reflection is only valid in a type-bound macro")?;
                    let [argument] = args.as_slice() else {
                        return Err(format!(
                            "std::macro::{name} expects one compile-time argument"
                        ));
                    };
                    if name != "str" {
                        return Err(format!("std::macro::{name} cannot be used here"));
                    }
                    let text = if reflection.check_type_call(argument, "type_name").is_ok() {
                        &reflection.type_name
                    } else {
                        reflection.member(argument)?
                    };
                    node.0 = TempExpr::Literal {
                        kind: TempLiteralKind::String,
                        text: serde_json::to_string(text).map_err(|error| error.to_string())?,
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
            if path.segments == ["std", "macro", name]
                && values.is_empty()
                && matches!(args.as_slice(), [(TempType::Path(path), _)] if path.segments == [self.type_parameter.as_str()])
            {
                return Ok(());
            }
        }
        Err(format!(
            "Expected std::macro::{name}<{}>()",
            self.type_parameter
        ))
    }

    fn member(&self, expression: &Spanned<TempExpr>) -> Result<&String, String> {
        if let TempExpr::Path(path) = &expression.0 {
            if let [name] = path.segments.as_slice() {
                if let Some(field) = self.members.get(name) {
                    return Ok(field);
                }
            }
        }
        Err(format!(
            "Expected a reflected field binding, found {}",
            expression.0.dump()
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
        [std, macro_module, name] if std == "std" && macro_module == "macro" => Some(name),
        _ => None,
    }
}
