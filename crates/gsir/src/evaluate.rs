//! Evaluate capability expressions without committing speculative branch bindings.
use crate::{proof::Bindings, solver::path_type};
use mlc_core::{FileId, Marks};
use mlc_syntax::parser::out::TempGeneric;
use mlc_syntax::parser::out::{
    CapabilityExpr as Expr, Spanned, TempConstraints, TempGenericParam, TempPath, TempType,
};
use std::collections::HashMap;

type Ty = Spanned<TempType>;
type Evidence<H> = HashMap<<H as Host>::Key, <H as Host>::Method>;
type Checked<T> = Result<T, String>;
pub trait Host: Sized {
    type Item: Copy + Eq;
    type Key: Eq + std::hash::Hash;
    type Method;
    fn is_pack(&self, item: Self::Item) -> bool;
    fn equal(&mut self, env: &Bindings<Self::Item>, left: &Ty, right: &Ty) -> Checked<bool>;
    fn items(
        &mut self,
        env: &Bindings<Self::Item>,
        source: &Ty,
        members: bool,
    ) -> Checked<Vec<Self::Item>>;
    fn call(
        &mut self,
        env: &Bindings<Self::Item>,
        path: &TempPath,
        args: &[Ty],
        item: Option<Self::Item>,
    ) -> Checked<Evidence<Self>>;
    fn interface(
        &mut self,
        env: &mut Bindings<Self::Item>,
        target: &Ty,
        parameters: &[TempGenericParam],
        requirements: &[Spanned<TempConstraints>],
    ) -> Checked<Evidence<Self>>;
}
/// Check the declaration header and its bounds before evaluating the expression.
pub fn prove<H: Host>(
    host: &mut H,
    definition: &TempGeneric,
    variadic: bool,
    args: &[H::Item],
    marks: &[Marks],
    consumer: FileId,
) -> Checked<Evidence<H>> {
    let (expression, _) = definition
        .expression
        .as_ref()
        .ok_or("missing capability expression")?;
    let mut env = Bindings::bind(definition, variadic, args, marks, consumer, |ty| {
        host.is_pack(ty)
    })?;
    bounds(host, &env, &definition.parameters)?;
    evaluate(host, &mut env, expression)
}

pub fn bounds<H: Host>(
    host: &mut H,
    env: &Bindings<H::Item>,
    params: &[TempGenericParam],
) -> Checked<()> {
    env.bounds(params, |ty, path, args| {
        if !host.is_pack(ty) {
            host.call(env, path, args, Some(ty))?;
        }
        Ok(())
    })
}

fn evaluate<H: Host>(
    host: &mut H,
    env: &mut Bindings<H::Item>,
    expr: &Expr,
) -> Checked<Evidence<H>> {
    match expr {
        Expr::MacroUnit { unit, .. } => {
            return Err(format!(
                "Unresolved macro unit requirement {}",
                unit.0.segments.join("::")
            ));
        }
        Expr::And(lhs, rhs) => {
            let mut methods = evaluate(host, env, &lhs.0)?;
            methods.extend(evaluate(host, env, &rhs.0)?);
            Ok(methods)
        }
        Expr::Or(lhs, rhs) => {
            let mut left = env.clone();
            let mut right = env.clone();
            match (
                evaluate(host, &mut left, &lhs.0),
                evaluate(host, &mut right, &rhs.0),
            ) {
                (Err(a), Err(b)) => Err(format!("neither alternative matched ({a}) or ({b})")),
                (Ok(m), Err(_)) => {
                    *env = left;
                    Ok(m)
                }
                (Err(_), Ok(m)) => {
                    *env = right;
                    Ok(m)
                }
                (Ok(mut a), Ok(b)) => {
                    env.join(left, right);
                    a.extend(b);
                    Ok(a)
                }
            }
        }

        Expr::Equal(lhs, rhs) => {
            if !host.equal(env, lhs, rhs)? {
                return Err(format!("expected {} == {}", lhs.0.dump(), rhs.0.dump()));
            }
            Ok(HashMap::new())
        }
        Expr::Call(path, args) => host.call(env, path, args, None),
        Expr::All {
            source,
            members,
            predicate,
        } => {
            let items = host.items(env, source, *members)?;
            let (path, args) = path_type(&predicate.0).ok_or("expected a capability for all")?;
            for (index, item) in items.into_iter().enumerate() {
                host.call(env, path, args, Some(item))
                    .map_err(|e| format!("element {index}: {e}"))?;
            }
            Ok(HashMap::new())
        }
        Expr::Interface {
            target,
            parameters,
            requirements,
        } => host.interface(env, target, parameters, requirements),
    }
}
