//! Bind one trailing Types parameter to an interned sequence. Keep symbolic
//! pack positions in signatures until the surrounding instance is concrete.
use super::TypeContext;
use crate::ast::symbols::SymbolLookup;
use crate::ast::{
    Config, GenericIndex, TypeIndex,
    symbols::Resolution,
    types::{CompileType, TypeLookup},
};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::{Span, Spanned, TempType};
use std::collections::HashMap;

pub fn format(items: &[TypeIndex], symbols: &(impl TypeLookup + ?Sized)) -> String {
    mlc_type::format_pack::<super::CompilerTypes>(items, symbols)
}

pub fn intern(items: Vec<TypeIndex>, s: &mut (impl super::TypeStorage + ?Sized)) -> TypeIndex {
    let name = format(&items, s);
    s.insert_type(name, CompileType::TypePack(items))
}

pub fn parameter(ty: TypeIndex, s: &dyn SymbolLookup) -> Option<GenericIndex> {
    if ty.is_empty() {
        return None;
    }
    match s.get_type(ty).unqualified(s) {
        CompileType::Generic(id) if s.get_generic(*id).type_pack => Some(*id),
        _ => None,
    }
}

pub fn unresolved(types: &[TypeIndex], s: &dyn SymbolLookup) -> bool {
    types.iter().any(|ty| parameter(*ty, s).is_some())
}

pub fn expand(types: Vec<TypeIndex>, s: &dyn SymbolLookup) -> Vec<TypeIndex> {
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

pub fn trailing(
    names: &[String],
    indices: &HashMap<String, GenericIndex>,
    s: &dyn SymbolLookup,
) -> bool {
    names
        .last()
        .and_then(|n| indices.get(n))
        .is_some_and(|id| s.get_generic(*id).type_pack)
}

pub fn bind(
    config: &mut Config,
    mut args: Vec<TypeIndex>,
    count: usize,
    variadic: bool,
    span: Span,
    s: &mut dyn super::TypeStorage,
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

pub fn resolve_list(
    config: &mut Config,
    args: Vec<Spanned<TempType>>,
    s: &mut dyn Resolution,
    ctx: Option<&dyn TypeContext>,
) -> Option<Vec<TypeIndex>> {
    let args = resolve_slots(config, args, s, ctx)?;
    Some(expand(args, s))
}

pub fn resolve_slots(
    config: &mut Config,
    args: Vec<Spanned<TempType>>,
    s: &mut dyn Resolution,
    ctx: Option<&dyn TypeContext>,
) -> Option<Vec<TypeIndex>> {
    let mut out = Vec::new();
    for arg in args {
        if let TempType::ConstArgument(expr) = &arg.0
            && let crate::parser::out::TempExpr::Member {
                base,
                name,
                indirect: false,
                ..
            } = expr.as_ref()
            && name == "types"
            && let crate::parser::out::TempExpr::Path(path) = &base.0
            && let [pack] = path.segments.as_slice()
            && let Some(id) = ctx.and_then(|cx| cx.resolve_generic(&format!("$args:{pack}"), s))
        {
            out.push(id);
            continue;
        }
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

pub fn explicit(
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

pub fn expand_params(
    params: Vec<TypeIndex>,
    contract: &mut crate::ast::contract::Contract,
    s: &dyn SymbolLookup,
) -> Vec<TypeIndex> {
    if !contract.writes.is_empty()
        && params
            .iter()
            .any(|t| matches!(s.get_type(*t), CompileType::TypePack(_)))
    {
        let mut offset = 0;
        let ranges: Vec<_> = params
            .iter()
            .map(|t| {
                let start = offset;
                offset += match s.get_type(*t) {
                    CompileType::TypePack(items) => items.len(),
                    _ => 1,
                };
                start..offset
            })
            .collect();
        let mut expanded = vec![];
        for &(from, to) in &contract.writes {
            for i in ranges[from].clone() {
                for j in ranges[to].clone() {
                    expanded.push((i, j));
                }
            }
        }
        contract.writes = expanded;
    }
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
pub fn split_constants(
    config: &mut Config,
    args: &mut Vec<Spanned<TempType>>,
    count: usize,
    names: &[String],
    indices: &HashMap<String, GenericIndex>,
    s: &dyn SymbolLookup,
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
