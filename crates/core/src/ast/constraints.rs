//! Link capability declarations to template parameters. Arena identities are
//! package local. Imported and re-exported names always pass through Resolution.
use super::{
    Config, ExportSymbol, GenericIndex, TypeIndex,
    builtins::Builtin,
    capability,
    generic::GenericParameter,
    symbols::Resolution,
    types::{CompileType, pack},
};
use crate::{
    diagnostic::error::{CompileError, IllegalUseError, ResolveError},
    parser::out::{Span, Spanned, TempGeneric, TempGenericParam, TempPath, TempType},
    visibility::TempVisibilityExt,
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Declaration {
    pub syntax: Arc<TempGeneric>,
    pub exported: bool,
    pub variadic: bool,
    pub summary: Option<Arc<capability::Summary>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Bound {
    pub id: GenericIndex,
    pub args: Vec<TypeIndex>,
    pub syntax: Vec<Spanned<TempType>>,
    pub receiver_slot: Option<u32>,
    pub argument_owner: Option<super::config::FileId>,
}

pub(crate) fn find(config: &Config, path: &TempPath, s: &dyn Resolution) -> Option<GenericIndex> {
    let raw = path.segments.join("::");
    let name = s.using_target(config, &raw).unwrap_or(raw);
    let (table, site) = s.lexical().unwrap_or((s.local(), config));
    if let Some(id) = table
        .generics
        .parameters
        .get_by_name(&site.symbol_name(&name))
        .or_else(|| table.generics.parameters.get_by_name(&name))
        && table.capabilities.contains_key(&id)
    {
        return Some(id);
    }
    match s.named_export(config, &name)? {
        ExportSymbol::Capability(id) => Some(id),
        _ => None,
    }
}

pub(crate) fn predicate(c: &Config, path: &TempPath, s: &dyn Resolution) -> Option<&'static str> {
    match super::dispatch::builtin(c, path, s)? {
        Builtin::Predicate(name) => Some(name),
        _ => None,
    }
}
pub(crate) fn declaration(id: GenericIndex, s: &dyn Resolution) -> &Declaration {
    &s.table(id.file_id()).capabilities[&id]
}
pub(crate) fn definition(id: GenericIndex, s: &dyn Resolution) -> &TempGeneric {
    &declaration(id, s).syntax
}
pub(crate) fn error(c: &mut Config, span: Span, reason: impl Into<String>) {
    c.submit_error(
        CompileError::IllegalUse(IllegalUseError::Capability {
            reason: reason.into(),
        }),
        span,
    );
}
fn is_pack(c: &Config, s: &dyn Resolution, p: &TempGenericParam) -> bool {
    p.constraint
        .as_ref()
        .is_some_and(|(path, _)| super::dispatch::builtin(c, path, s) == Some(Builtin::Types))
}
pub(crate) fn declare(c: &mut Config, s: &mut dyn Resolution, items: Vec<TempGeneric>) {
    let mut ids = Vec::with_capacity(items.len());
    for syntax in items {
        if syntax.expression.is_none() {
            c.submit_error(
                CompileError::Resolve(ResolveError::LegacyConstraint),
                syntax.name_span,
            );
            continue;
        }
        let mut names = HashSet::new();
        let count = syntax.parameters.len();
        if count == 0 {
            error(c, syntax.name_span, "A capability needs a subject type");
            continue;
        }
        for (i, p) in syntax.parameters.iter().enumerate() {
            if !names.insert(&p.name) {
                c.submit_error(
                    CompileError::IllegalUse(IllegalUseError::DuplicateVariable {
                        name: p.name.clone(),
                    }),
                    p.name_span,
                );
            }
            if p.const_type.is_some()
                || p.specialization.is_some()
                || p.constraint.is_some()
                    && (!is_pack(c, s, p) || i + 1 != count || !p.constraint_args.is_empty())
            {
                error(
                    c,
                    p.name_span,
                    "Use an expression for capability requirements. Only a trailing std::meta::Types pack is allowed",
                );
            }
        }
        let variadic = is_pack(c, s, syntax.parameters.last().unwrap());
        let exported = syntax.visibility.normal_export(c, &syntax.name_span);
        let name = c.symbol_name(&syntax.name);
        let id = s
            .local_mut()
            .generics
            .parameters
            .insert(name.clone(), GenericParameter::empty(name));
        ids.push((id, syntax.name_span));
        s.local_mut().declarations_mut().capabilities.insert(
            id,
            Declaration {
                syntax: Arc::new(syntax),
                exported,
                variadic,
                summary: None,
            },
        );
    }
    if c.is_poisoned() {
        return;
    }
    for (id, span) in ids {
        match capability::summary(c, s, id) {
            Ok(summary) => {
                s.local_mut()
                    .declarations_mut()
                    .capabilities
                    .get_mut(&id)
                    .unwrap()
                    .summary = Some(Arc::new(summary))
            }
            Err(reason) => error(c, span, reason),
        }
    }
}

pub(crate) fn bind(
    c: &mut Config,
    s: &mut dyn Resolution,
    p: &TempGenericParam,
    types: &HashMap<String, TypeIndex>,
) -> Option<Bound> {
    let (path, span) = p.constraint.as_ref()?;
    let Some(id) = find(c, path, s) else {
        c.submit_error(
            CompileError::Resolve(ResolveError::UnknownConstraint),
            *span,
        );
        return None;
    };
    let mut args = Vec::new();
    for arg in &p.constraint_args {
        let mut t = &arg.0;
        while let TempType::Associated(_, inner) = t {
            t = &inner.0;
        }
        if matches!(t, TempType::Path(path) if path.segments == ["void"]) {
            args.push(TypeIndex::empty());
        } else if let Some(projected) =
            super::types::callable::query(c, arg, s, Some(types), true, true)
        {
            args.push(projected?);
        } else {
            args.extend(pack::resolve_slots(c, vec![arg.clone()], s, Some(types))?);
        }
    }
    let declaration = declaration(id, s);
    let count = declaration.syntax.parameters.len();
    if !pack::unresolved(&args, s)
        && if declaration.variadic {
            args.len() + 2 < count
        } else {
            args.len() + 1 != count
        }
    {
        c.submit_error(
            CompileError::IllegalUse(IllegalUseError::GenericCountMismatch),
            *span,
        );
        return None;
    }
    Some(Bound {
        id,
        args,
        syntax: p.constraint_args.clone(),
        receiver_slot: p.receiver_slot,
        argument_owner: p.argument_owner.map(super::config::FileId::from_target),
    })
}

pub(crate) fn check(
    c: &mut Config,
    s: &mut dyn Resolution,
    id: GenericIndex,
    actual: TypeIndex,
    map: &HashMap<GenericIndex, TypeIndex>,
    span: Span,
) -> Result<(), String> {
    let Some(bound) = s.get_generic(id).bound.clone() else {
        return Ok(());
    };
    let mut args = vec![actual];
    for t in &bound.args {
        let ty = if let Some(projection) = (!t.is_empty())
            .then(|| s.get_type(*t).unqualified(s))
            .and_then(|ty| {
                let CompileType::Generic(p) = ty else {
                    return None;
                };
                s.get_generic(*p)
                    .projection
                    .clone()
                    .filter(|p| p.callable_owner().is_some())
            }) {
            projection.instantiate_for(c, map, s, span, Some(id))
        } else {
            super::gir::substitute(c, *t, map, s, &Default::default(), span)
        }
        .ok_or("Cannot resolve capability argument")?;
        args.push(ty);
    }
    let info = declaration(bound.id, s);
    let count = info.syntax.parameters.len();
    let variadic = info.variadic;
    let args = pack::bind(c, pack::expand(args, s), count, variadic, span, s)
        .ok_or("Incorrect number of capability arguments")?;
    // An Args requirement is applied to the caller's expression. Its
    // synthetic helper lives in the macro module, but the expression does not.
    let consumer = bound.argument_owner.unwrap_or_else(|| id.file_id());
    let result = capability::prove_marked(
        c,
        s,
        bound.id,
        &args,
        span,
        consumer,
        bound.receiver_slot,
        &bound.syntax,
    );
    if result.is_err()
        && bound.argument_owner.is_some()
        && !c.is_poisoned()
        && actual.is_ref(s)
        && let Some(base) = actual.deref(s)
    {
        let mut fallback = args;
        fallback[0] = base;
        return capability::prove_marked(
            c,
            s,
            bound.id,
            &fallback,
            span,
            consumer,
            bound.receiver_slot,
            &bound.syntax,
        );
    }
    result
}

pub(crate) fn probe(
    c: &mut Config,
    s: &mut dyn Resolution,
    path: &TempPath,
    ty: TypeIndex,
    allow_reference: bool,
    span: Span,
) -> Option<bool> {
    let Some(id) = find(c, path, s) else {
        c.submit_error(CompileError::Resolve(ResolveError::UnknownConstraint), span);
        return None;
    };
    if ty.is_empty() {
        return Some(false);
    }
    let mut probe = c.worker();
    Some(
        capability::prove(&mut probe, s, id, &[ty], span).is_ok()
            || (allow_reference
                && ty.is_ref(s)
                && ty.deref(s).is_some_and(|inner| {
                    capability::prove(&mut probe, s, id, &[inner], span).is_ok()
                })),
    )
}

pub(crate) fn contains(
    c: &mut Config,
    s: &dyn Resolution,
    a: &TempPath,
    b: &TempPath,
    span: Span,
) -> Option<bool> {
    let summary = |path| find(c, path, s).and_then(|id| declaration(id, s).summary.as_ref());
    let (Some(a), Some(b)) = (summary(a), summary(b)) else {
        c.submit_error(CompileError::Resolve(ResolveError::UnknownConstraint), span);
        return None;
    };
    Some(a.contains(b))
}

pub(crate) fn validate(
    c: &mut Config,
    s: &mut dyn Resolution,
    id: GenericIndex,
    actual: TypeIndex,
    map: &HashMap<GenericIndex, TypeIndex>,
    span: Span,
) -> bool {
    if !id.check_argument(actual, c, s, span) {
        return false;
    }
    if let Err(reason) = check(c, s, id, actual, map, span) {
        if !c.is_poisoned() {
            error(
                c,
                span,
                format!("Type does not satisfy generic requirement: {reason}"),
            );
        }
        return false;
    }
    true
}
