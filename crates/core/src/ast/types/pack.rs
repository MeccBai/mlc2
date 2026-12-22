//! Bind one trailing Types parameter to an interned sequence. Keep symbolic
//! pack positions in signatures until the surrounding instance is concrete.
use super::TypeContext;
use crate::ast::{
    Config, GenericIndex, TypeIndex,
    symbols::Resolution,
    types::{CompileType, TypeLookup},
};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::{Span, Spanned, TempType};
use std::collections::HashMap;

pub(crate) fn format(items: &[TypeIndex], symbols: &(impl TypeLookup + ?Sized)) -> String {
    format!(
        "std::meta::Types<{}>",
        items
            .iter()
            .map(|x| x.format(symbols))
            .collect::<Vec<_>>()
            .join(",")
    )
}

pub(crate) fn intern(items: Vec<TypeIndex>, s: &mut dyn Resolution) -> TypeIndex {
    let name = format(&items, s);
    s.local_mut()
        .types
        .insert(name, CompileType::TypePack(items))
}

pub(crate) fn parameter(ty: TypeIndex, s: &dyn Resolution) -> Option<GenericIndex> {
    if ty.is_empty() {
        return None;
    }
    match s.get_type(ty).unqualified(s) {
        CompileType::Generic(id) if s.get_generic(*id).type_pack => Some(*id),
        _ => None,
    }
}

pub(crate) fn unresolved(types: &[TypeIndex], s: &dyn Resolution) -> bool {
    types.iter().any(|ty| parameter(*ty, s).is_some())
}

pub(crate) fn expand(types: Vec<TypeIndex>, s: &dyn Resolution) -> Vec<TypeIndex> {
    if !types
        .iter()
        .any(|t| !t.is_empty() && matches!(s.get_type(*t), CompileType::TypePack(_)))
    {
        return types;
    }
    let mut flat = Vec::new();
    for ty in types {
        if !ty.is_empty()
            && let CompileType::TypePack(items) = s.get_type(ty)
        {
            flat.extend_from_slice(items);
        } else {
            flat.push(ty);
        }
    }
    flat
}

pub(crate) fn trailing(
    names: &[String],
    indices: &HashMap<String, GenericIndex>,
    s: &dyn Resolution,
) -> bool {
    names
        .last()
        .and_then(|n| indices.get(n))
        .is_some_and(|id| s.get_generic(*id).type_pack)
}

pub(crate) fn bind(
    config: &mut Config,
    mut args: Vec<TypeIndex>,
    count: usize,
    variadic: bool,
    span: Span,
    s: &mut dyn Resolution,
) -> Option<Vec<TypeIndex>> {
    if variadic && args.len() >= count - 1 {
        let tail = args.split_off(count - 1);
        args.push(intern(tail, s));
    } else if args.len() != count {
        config.submit_error(
            CompileError::IllegalUse(IllegalUseError::GenericCountMismatch),
            span,
        );
        return None;
    }
    Some(args)
}

pub(crate) fn resolve_list(
    config: &mut Config,
    args: Vec<Spanned<TempType>>,
    s: &mut dyn Resolution,
    ctx: Option<&dyn TypeContext>,
) -> Option<Vec<TypeIndex>> {
    let args = resolve_slots(config, args, s, ctx)?;
    Some(expand(args, s))
}

pub(crate) fn resolve_slots(
    config: &mut Config,
    args: Vec<Spanned<TempType>>,
    s: &mut dyn Resolution,
    ctx: Option<&dyn TypeContext>,
) -> Option<Vec<TypeIndex>> {
    let mut out = Vec::new();
    for arg in args {
        if let Some(result) = super::callable::query(config, &arg, s, ctx, true, false) {
            out.push(result?);
            continue;
        }
        let mut t = &arg.0;
        while let TempType::Associated(_, inner) = t {
            t = &inner.0;
        }
        if let TempType::Path(p) = t
            && let [base, name] = p.segments.as_slice()
            && let Some(owner) = ctx.and_then(|cx| cx.resolve_generic(base, s))
            && (parameter(owner, s).is_some()
                || matches!(s.get_type(owner), CompileType::TypePack(_)))
        {
            out.push(super::callable::project(
                owner,
                name.clone(),
                config,
                s,
                arg.1,
            )?);
            continue;
        }
        if let TempType::Path(p) = t
            && let [name] = p.segments.as_slice()
            && let Some(id) = ctx.and_then(|cx| cx.resolve_generic(name, s))
        {
            if matches!(s.get_type(id), CompileType::TypePack(_)) || parameter(id, s).is_some() {
                out.push(id);
                continue;
            }
        }
        out.push(super::resolve_type(config, arg, s, ctx)?);
    }
    Some(out)
}

pub(crate) fn explicit(
    config: &mut Config,
    mut args: Vec<Spanned<TempType>>,
    names: &[String],
    indices: &HashMap<String, GenericIndex>,
    constants: usize,
    span: Span,
    s: &mut dyn Resolution,
    ctx: Option<&dyn TypeContext>,
) -> Option<(HashMap<GenericIndex, TypeIndex>, Vec<Spanned<TempType>>)> {
    let constants = split_constants(config, &mut args, constants, names, indices, s, span)?;
    let args = resolve_list(config, args, s, ctx)?;
    let args = bind(
        config,
        args,
        names.len(),
        trailing(names, indices, s),
        span,
        s,
    )?;
    Some((
        names.iter().map(|n| indices[n]).zip(args).collect(),
        constants,
    ))
}

pub(crate) fn expand_params(
    params: Vec<TypeIndex>,
    contract: &mut crate::ast::contract::Contract,
    s: &dyn Resolution,
) -> Vec<TypeIndex> {
    if !contract.inputs.is_empty() {
        let mut marks = Vec::new();
        for (i, t) in params.iter().enumerate() {
            let count = match s.get_type(*t) {
                CompileType::TypePack(items) => items.len(),
                _ => 1,
            };
            marks.extend(std::iter::repeat_n(
                contract.inputs.get(i).cloned().unwrap_or_default(),
                count,
            ));
        }
        while marks.last().is_some_and(Vec::is_empty) {
            marks.pop();
        }
        contract.inputs = marks;
    }
    expand(params, s)
}
pub(crate) fn split_constants(
    config: &mut Config,
    args: &mut Vec<Spanned<TempType>>,
    count: usize,
    names: &[String],
    indices: &HashMap<String, GenericIndex>,
    s: &dyn Resolution,
    span: Span,
) -> Option<Vec<Spanned<TempType>>> {
    if count == 0 {
        return Some(Vec::new());
    }
    let start = if trailing(names, indices, s) {
        names.len() - 1
    } else {
        args.len().saturating_sub(count)
    };
    if start + count > args.len() {
        config.submit_error(
            CompileError::IllegalUse(IllegalUseError::GenericCountMismatch),
            span,
        );
        return None;
    }
    Some(args.drain(start..start + count).collect())
}
