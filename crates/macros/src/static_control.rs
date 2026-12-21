use super::*;
use reflection::MacroValue;

impl Expander<'_> {
    pub(super) fn static_control(
        &mut self,
        statement: &mut TempStmt,
        owner: usize,
        constants: &HashMap<String, Spanned<TempExpr>>,
        depth: usize,
    ) -> Result<bool, String> {
        if self.reflection.is_none() && self.pack.is_none() && self.call_site.is_none() {
            return Ok(false);
        }
        let (value, mut cases, mut fallback, allow_reference) = match statement {
            TempStmt::StaticIf {
                condition,
                then_scope,
                else_scope,
            } => {
                if let reflection::MacroValue::Bool(value) = self
                    .macro_evaluator(constants, owner)
                    .evaluate(condition, 0)?
                {
                    let mut selected = if value {
                        then_scope.clone()
                    } else {
                        else_scope.clone().unwrap_or_else(|| TempScope {
                            origin: None,
                            statements: vec![],
                        })
                    };
                    self.scope(&mut selected, owner, constants, depth + 1)?;
                    *statement = TempStmt::Anonymous(selected);
                    return Ok(true);
                }
                let TempExpr::Call { callee, args } = &condition.0 else {
                    return Err(
                        "static if expects std::meta::require_check(type, constraint)".into(),
                    );
                };
                if reflection::intrinsic(callee) == Some("contain") {
                    let [left, right] = args.as_slice() else {
                        return Err("contain expects two generic constraints".into());
                    };
                    let evaluator = self.macro_evaluator(constants, owner);
                    let (left, right) =
                        (evaluator.requirement(left)?, evaluator.requirement(right)?);
                    let mut then_scope = then_scope.clone();
                    let mut else_scope = else_scope.clone().unwrap_or(TempScope {
                        origin: None,
                        statements: vec![],
                    });
                    for scope in [&mut then_scope, &mut else_scope] {
                        self.expand_static_branch(scope, owner, constants, depth + 1, condition.1);
                    }
                    *statement = TempStmt::MacroContain {
                        left,
                        right,
                        then_scope,
                        else_scope,
                    };
                    return Ok(true);
                }
                let operation = reflection::intrinsic(callee);
                if !matches!(operation, Some("require_check" | "require_ref_check")) {
                    return Err(
                        "static if expects std::meta::require_check(type, constraint)".into(),
                    );
                }
                let [value, requirement] = args.as_slice() else {
                    return Err("require_check expects two arguments".into());
                };
                let path = self
                    .macro_evaluator(constants, owner)
                    .requirement(requirement)?;
                (
                    value.clone(),
                    vec![(path, then_scope.clone())],
                    else_scope.clone().unwrap_or(TempScope {
                        origin: None,
                        statements: vec![],
                    }),
                    operation == Some("require_ref_check"),
                )
            }
            TempStmt::StaticMatch { value, branches } => {
                if !matches!(branches.last(), Some((TempMatchPattern::Default, _)))
                    || branches
                        .iter()
                        .filter(|(p, _)| matches!(p, TempMatchPattern::Default))
                        .count()
                        != 1
                {
                    return Err("static match requires a final _ arm".into());
                }
                let mut cases = vec![];
                let mut fallback = None;
                for (pattern, scope) in branches {
                    match pattern {
                        TempMatchPattern::Default => fallback = Some(scope.clone()),
                        TempMatchPattern::Expression(requirement) => cases.push((
                            self.macro_evaluator(constants, owner)
                                .requirement(requirement)?,
                            scope.clone(),
                        )),
                    }
                }
                (
                    value.clone(),
                    cases,
                    fallback.ok_or("static match requires a final _ arm")?,
                    false,
                )
            }
            TempStmt::Expression((TempExpr::Call { callee, args }, _))
                if reflection::intrinsic(callee) == Some("assert") =>
            {
                let [condition] = args.as_slice() else {
                    return Err("std::meta::assert expects one bool".into());
                };
                let mut condition = condition.clone();
                self.expression(&mut condition, owner, constants, depth + 1)?;
                *statement = TempStmt::MacroAssert(condition);
                return Ok(true);
            }
            TempStmt::Expression((
                TempExpr::MacroCall {
                    path,
                    generics,
                    args,
                },
                _,
            )) if generics.is_empty() && path.segments == ["std", "meta", "panic"] => {
                let message = if let Some((pattern, args)) = args.split_first() {
                    let evaluator = self.macro_evaluator(constants, owner);
                    let MacroValue::Str(pattern) = evaluator.evaluate(pattern, 0)? else {
                        return Err("std::meta::panic! expects a const str pattern".into());
                    };
                    let arguments =
                        args.iter()
                            .map(|arg| match evaluator.evaluate(arg, 0)? {
                                MacroValue::Str(value) | MacroValue::Name(value) => Ok(value),
                                MacroValue::Count(value) => Ok(value.to_string()),
                                _ => match &arg.0 {
                                    TempExpr::Literal { text, .. } => Ok(text.clone()),
                                    _ => Err("std::meta::panic! requires compile-time arguments"
                                        .to_owned()),
                                },
                            })
                            .collect::<Result<Vec<_>, _>>()?;
                    format_message(&pattern, &arguments)?
                } else {
                    "macro expansion panicked".into()
                };
                *statement = TempStmt::MacroPanic(message);
                return Ok(true);
            }
            _ => return Ok(false),
        };
        if depth >= 64 {
            return Err("Macro static branches exceeded 64 nested scopes".into());
        }
        let (value, _) = self.meta_operand(&value, constants, owner, "static branch", true)?;
        let at = value.1;
        for scope in cases
            .iter_mut()
            .map(|(_, scope)| scope)
            .chain(std::iter::once(&mut fallback))
        {
            self.expand_static_branch(scope, owner, constants, depth + 1, at);
        }
        *statement = TempStmt::MacroSelect {
            allow_reference,
            value,
            cases,
            fallback,
        };
        Ok(true)
    }
    fn expand_static_branch(
        &mut self,
        scope: &mut TempScope,
        owner: usize,
        constants: &HashMap<String, Spanned<TempExpr>>,
        depth: usize,
        span: Span,
    ) {
        let generated = self.generated.len();
        let calls = self.calls.len();
        let result = if depth >= 64 {
            Err("Macro static branches exceeded 64 nested scopes".into())
        } else {
            self.scope(scope, owner, constants, depth)
        };
        if let Err(reason) = result {
            self.generated.truncate(generated);
            self.calls.truncate(calls);
            scope.statements = vec![(TempStmt::MacroPanic(reason), span)];
        }
    }
}

fn format_message(pattern: &str, arguments: &[String]) -> Result<String, String> {
    let mut chars = pattern.chars();
    let mut args = arguments.iter();
    let mut output = String::new();
    while let Some(c) = chars.next() {
        match (
            c,
            if matches!(c, '{' | '}') {
                chars.next()
            } else {
                None
            },
        ) {
            ('{', Some('}')) => output.push_str(
                args.next()
                    .ok_or("std::meta::panic! has too few arguments")?,
            ),
            ('{', Some('{')) => output.push('{'),
            ('}', Some('}')) => output.push('}'),
            ('{' | '}', _) => return Err("Invalid std::meta::panic! format pattern".into()),
            (c, _) => output.push(c),
        }
    }
    if args.next().is_some() {
        return Err("std::meta::panic! has too many arguments".into());
    }
    Ok(output)
}
