//! Expand member lists after generic substitution, before arity checks or evaluation.
use super::*;
use crate::ast::types::{CompileType, TypeContext, resolve_type};
use crate::parser::out::{TempCallee, TempExpr, TempStmt, rewrite::rewrite_expr};
use crate::{Bound, Input, Node};
use mlc_gsir::{Expr, Operand, members_argument};

enum Yield<'v, 'a> {
    Syntax(&'v str, &'v Spanned<TempExpr>),
    Bound(usize, &'a Operand, &'v Bound<'a>),
}

struct Spread<'v, 'a> {
    span: Span,
    ty: Option<&'v Spanned<TempType>>,
    body: Option<Yield<'v, 'a>>,
}

fn spread<'v, 'a>(node: &'v Node<'a>) -> Option<Spread<'v, 'a>> {
    match node {
        Node::Syntax(TempExpr::Control(stmt)) => {
            let TempStmt::MacroFor {
                binding,
                sequence,
                scope,
            } = stmt.as_ref()
            else {
                return None;
            };
            let ty = match &sequence.0 {
                TempExpr::Call {
                    callee: TempCallee::GenericPath { path, args: types },
                    args,
                } => members_argument(path, types, args.len()),
                _ => None,
            };
            let body = match scope.statements.as_slice() {
                [(TempStmt::Yield(value), _)] => Some(Yield::Syntax(&binding.0, value)),
                _ => None,
            };
            Some(Spread {
                span: sequence.1,
                ty,
                body,
            })
        }
        Node::Bound(expr, ctx) => {
            let Expr::Spread {
                slot,
                sequence,
                body,
                ..
            } = *expr
            else {
                return None;
            };
            let ty = sequence.0.spread_source();
            let body = body
                .spread_value()
                .map(|value| Yield::Bound(*slot, value, ctx));
            Some(Spread {
                span: sequence.1,
                ty,
                body,
            })
        }
        _ => None,
    }
}

impl<'a> Yield<'_, 'a> {
    fn field(&self, field: &str) -> Input<'a> {
        let (binding, body) = match *self {
            Self::Syntax(binding, body) => (binding, body),
            Self::Bound(slot, value, ctx) => {
                return ctx.with_field(slot, field.to_owned()).input(value);
            }
        };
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
                && matches!(&source.0, TempExpr::Path(path) if path.segments == [binding])
            {
                *e = TempExpr::Member {
                    base: base.clone(),
                    indirect: *indirect,
                    generics: vec![],
                    name: field.to_owned(),
                    name_span: key.1,
                };
            }
        });
        (Node::Syntax(expr.0), expr.1)
    }
}

pub(super) fn list<'a>(
    config: &mut Config,
    values: Vec<Input<'a>>,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<Vec<Input<'a>>, ElirError> {
    if !values.iter().any(|v| spread(&v.0).is_some()) {
        return Ok(values);
    }
    let mut result = Vec::with_capacity(values.len());
    for value in values {
        let Some(Spread { span, ty, body }) = spread(&value.0) else {
            result.push(value);
            continue;
        };
        let Some(ty) = ty else {
            crate::ast::const_generic::invalid(
                config,
                "Expected std::meta::members_of<T>() in an expression list",
                span,
            );
            return Err(ElirError { span });
        };
        let id = resolve_type(
            config,
            ty.clone(),
            symbols,
            context.map(|c| c as &dyn TypeContext),
        )
        .ok_or(ElirError { span })?;
        let CompileType::Unit(unit) = symbols.get_type(id).unqualified(symbols) else {
            crate::ast::const_generic::invalid(config, "members_of requires a Unit", span);
            return Err(ElirError { span });
        };
        let Some(body) = body else {
            crate::ast::const_generic::invalid(
                config,
                "Expected one expression in static for",
                span,
            );
            return Err(ElirError { span });
        };
        result.extend(unit.members.iter().map(|field| body.field(&field.name)));
    }
    Ok(result)
}
