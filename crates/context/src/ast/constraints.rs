//! Link capability declarations to template parameters. Arena identities are
//! package local. Imported and re-exported names always pass through SymbolLookup.
use super::types::callable::ResolveProjection;
use super::{
    Config, ExportSymbol, GenericIndex, TypeIndex,
    builtins::Builtin,
    capability,
    generic::GenericParameter,
    symbols::Resolution,
    types::{CompileType, pack},
};
use crate::ast::ops::*;
use crate::ast::symbols::SymbolLookup;
use crate::{
    diagnostic::error::{CompileError, IllegalUseError, ResolveError},
    parser::out::{Span, TempGeneric, TempGenericParam, TempPath},
    visibility::TempVisibilityExt,
};
use mlc_gsir::constraints::{self as gsir, HeaderError};
use std::{collections::HashMap, sync::Arc};

pub type Declaration = gsir::Declaration<GenericIndex>;
pub type Bound = gsir::Bound<GenericIndex, TypeIndex>;

pub fn find(config: &Config, path: &TempPath, s: &dyn SymbolLookup) -> Option<GenericIndex> {
    let raw = path.segments.join("::");
    let name = s.using_target(config, &raw).unwrap_or(raw);
    let (table, site) = s.lexical_symbols().unwrap_or((s.current_symbols(), config));
    if let Some(id) = table
        .parameter_by_name(&site.symbol_name(&name))
        .or_else(|| table.parameter_by_name(&name))
        && table.capability(id).is_some()
    {
        return Some(id);
    }
    match s.named_export(config, &name)? {
        ExportSymbol::Capability(id) => Some(id),
        _ => None,
    }
}

pub fn predicate(c: &Config, path: &TempPath, s: &dyn SymbolLookup) -> Option<&'static str> {
    match super::dispatch::builtin(c, path, s)? {
        Builtin::Predicate(name) => Some(name),
        _ => None,
    }
}
pub fn declaration(id: GenericIndex, s: &dyn SymbolLookup) -> &Declaration {
    s.symbols_in(id.file_id()).capability(id).unwrap()
}
pub fn definition(id: GenericIndex, s: &dyn SymbolLookup) -> &TempGeneric {
    &declaration(id, s).syntax
}
pub fn error(c: &mut Config, span: Span, reason: impl Into<String>) {
    c.submit_error(
        CompileError::IllegalUse(IllegalUseError::Capability {
            reason: reason.into(),
        }),
        span,
    );
}
fn is_pack(c: &Config, s: &dyn SymbolLookup, p: &TempGenericParam) -> bool {
    p.constraint
        .as_ref()
        .is_some_and(|(path, _)| super::dispatch::builtin(c, path, s) == Some(Builtin::Types))
}
// Only capabilities whose subject *itself* is variadic bind a pack. A
// callable with a trailing variadic argument still constrains one function.
pub(super) fn pack_subject(c: &Config, s: &dyn SymbolLookup, path: &TempPath) -> bool {
    super::dispatch::builtin(c, path, s) == Some(Builtin::Types)
        || find(c, path, s).is_some_and(|id| {
            let d = declaration(id, s);
            d.variadic && d.syntax.parameters.len() == 1
        })
}
pub fn declare(c: &mut Config, s: &mut dyn Resolution, items: Vec<TempGeneric>) {
    let mut ids = Vec::with_capacity(items.len());
    for mut syntax in items {
        let mut errors = Vec::new();
        let variadic = gsir::validate_header(
            &syntax,
            |p| is_pack(c, s, p),
            |span, e| errors.push((span, e)),
        );
        for (span, issue) in errors {
            match issue {
                HeaderError::Legacy => {
                    c.submit_error(CompileError::Resolve(ResolveError::LegacyConstraint), span)
                }
                HeaderError::MissingSubject => error(c, span, "A capability needs a subject type"),
                HeaderError::Duplicate(name) => c.submit_error(
                    CompileError::IllegalUse(IllegalUseError::DuplicateVariable { name }),
                    span,
                ),
                HeaderError::InvalidParameter => error(
                    c,
                    span,
                    "Use an expression for capability requirements. Only a trailing std::meta::Types pack is allowed",
                ),
            }
        }
        let Some(variadic) = variadic else { continue };
        if let Err((span, reason)) = mlc_gsir::aliases::expand(&mut syntax) {
            error(c, span, reason);
            continue;
        }
        let exported = syntax.visibility.normal_export(c, &syntax.name_span);
        let name = c.symbol_name(&syntax.name);
        let id = s
            .edit_symbols()
            .insert_parameter(name.clone(), GenericParameter::empty(name));
        ids.push((id, syntax.name_span));
        s.edit_symbols().declare_capability(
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
            Ok(summary) => s.edit_symbols().set_capability_summary(id, summary),
            Err(reason) => error(c, span, reason),
        }
    }
}

pub fn bind(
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
    let bound = gsir::bind(id, p, TypeIndex::empty(), |arg, args| {
        if let Some(projected) = super::types::callable::query(c, arg, s, Some(types), true, true) {
            args.push(projected?);
        } else {
            args.extend(pack::resolve_slots(c, vec![arg.clone()], s, Some(types))?);
        }
        Some(())
    })?;
    if !pack::unresolved(&bound.args, s) && !declaration(id, s).accepts_arity(bound.args.len() + 1)
    {
        c.submit_error(
            CompileError::IllegalUse(IllegalUseError::GenericCountMismatch),
            *span,
        );
        return None;
    }
    Some(bound)
}

pub fn check(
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
    let args = gsir::arguments(&bound, actual, |t| {
        if let Some(projection) = (!t.is_empty())
            .then(|| s.get_type(t).unqualified(s))
            .and_then(|ty| {
                let CompileType::Generic(p) = ty else {
                    return None;
                };
                s.get_generic(*p)
                    .projection
                    .clone()
                    .filter(|p| p.callable_owner().is_some())
            })
        {
            projection.instantiate_for(c, map, s, span, Some(id))
        } else {
            super::substitute::substitute(c, t, map, s, &Default::default(), span)
        }
    })?;
    let info = declaration(bound.id, s);
    let count = info.syntax.parameters.len();
    let variadic = info.variadic;
    let args = pack::bind(c, pack::expand(args, s), count, variadic, span, s)
        .ok_or("Incorrect number of capability arguments")?;
    // An Args requirement is applied to the caller's expression. Its
    // synthetic helper lives in the macro module, but the expression does not.
    let consumer = bound.argument_owner.unwrap_or_else(|| id.file_id());
    gsir::match_subject(
        &mut (c, s),
        args,
        bound.argument_owner.is_some(),
        |(c, s), args| {
            capability::prove_marked(
                c,
                *s,
                bound.id,
                args,
                span,
                consumer,
                bound.receiver_slot,
                &bound.syntax,
            )
        },
        |(c, s)| {
            if !c.is_poisoned() && actual.is_ref(*s) {
                actual.deref(*s)
            } else {
                None
            }
        },
    )
}

pub fn probe(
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
        gsir::match_subject(
            s,
            [ty],
            allow_reference,
            |s, args| capability::prove(&mut probe, s, id, args, span),
            |s| ty.is_ref(s).then(|| ty.deref(s)).flatten(),
        )
        .is_ok(),
    )
}

pub fn contains(
    c: &mut Config,
    s: &dyn SymbolLookup,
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

pub fn validate(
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
