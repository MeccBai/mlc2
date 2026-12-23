//! Expand member lists after generic substitution, before arity checks or evaluation.
use super::*;
use crate::ast::types::{CompileType, TypeContext, resolve_type};
use crate::parser::out::{TempCallee, TempStmt, rewrite::rewrite_expr};

pub(super) fn list(
    config: &mut Config,
    values: Vec<Spanned<TempExpr>>,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<Vec<Spanned<TempExpr>>, ElirError> {
    if !values
        .iter()
        .any(|v| matches!(&v.0,TempExpr::Control(s) if matches!(**s,TempStmt::MacroFor{..})))
    {
        return Ok(values);
    }
    let mut result = Vec::new();
    for value in values {
        let TempExpr::Control(stmt) = &value.0 else {
            result.push(value);
            continue;
        };
        let TempStmt::MacroFor {
            binding,
            sequence,
            scope,
        } = &**stmt
        else {
            result.push(value);
            continue;
        };
        let span = sequence.1;
        let ty = match &sequence.0 {
            TempExpr::Call {
                callee: TempCallee::GenericPath { path, args: types },
                args,
            } if path.segments == ["std", "meta", "members_of"]
                && types.len() == 1
                && args.is_empty() =>
            {
                types[0].clone()
            }
            _ => {
                crate::ast::const_generic::invalid(
                    config,
                    "Expected std::meta::members_of<T>() in an expression list",
                    span,
                );
                return Err(ElirError { span });
            }
        };
        let id = resolve_type(config, ty, symbols, context.map(|c| c as &dyn TypeContext))
            .ok_or(ElirError { span })?;
        let CompileType::Unit(unit) = symbols.get_type(id).unqualified(symbols) else {
            crate::ast::const_generic::invalid(config, "members_of requires a Unit", span);
            return Err(ElirError { span });
        };
        let [(TempStmt::Yield(body), _)] = scope.statements.as_slice() else {
            crate::ast::const_generic::invalid(
                config,
                "Expected one expression in static for",
                span,
            );
            return Err(ElirError { span });
        };
        for field in &unit.members {
            let mut expr = body.clone();
            rewrite_expr(&mut expr, &|e| {
                if let TempExpr::MacroMember {
                    base,
                    indirect,
                    binding: key,
                } = e
                    && let TempExpr::Member {
                        base: source,
                        name,
                        indirect: false,
                        ..
                    } = &key.0
                    && name == "name"
                    && matches!(&source.0,TempExpr::Path(path) if path.segments.as_slice()==std::slice::from_ref(&binding.0))
                {
                    *e = TempExpr::Member {
                        base: base.clone(),
                        indirect: *indirect,
                        generics: vec![],
                        name: field.name.clone(),
                        name_span: key.1,
                    };
                }
            });
            result.push(expr);
        }
    }
    Ok(result)
}
