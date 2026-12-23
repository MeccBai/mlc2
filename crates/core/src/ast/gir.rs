//! Specialization of generic signatures and bound, structured bodies.
//! A template uses parameter slots rather than per-instance variable ids.
//! No instance-local indices are written back to the template.

use super::{
    GenericIndex, TypeIndex, config::Config, function::InstantiationActives, symbols::Resolution,
};
use crate::parser::out::Span;
use std::collections::HashMap;

mod body;
pub(super) mod verify;
#[cfg(test)]
mod tests;
pub(super) use body::body;
pub(crate) use mlc_gir::Body;

pub(super) fn substitute(
    config: &mut Config,
    ty: TypeIndex,
    params: &HashMap<GenericIndex, TypeIndex>,
    symbols: &mut dyn Resolution,
    actives: &InstantiationActives,
    span: Span,
) -> Option<TypeIndex> {
    if ty.is_empty() {
        Some(ty)
    } else {
        ty.instantiation(config, params, symbols, Some(actives), span)
    }
}

/// Interpret type slots once per signature. In particular, repeated references
/// to a projected type share the same result. A projection may resolve to void.
pub(super) fn signature(
    config: &mut Config,
    parameters: &mut [(TypeIndex, String)],
    returns: &mut Option<TypeIndex>,
    generics: &HashMap<GenericIndex, TypeIndex>,
    symbols: &mut dyn Resolution,
    actives: &InstantiationActives,
    span: Span,
) -> Option<()> {
    let mut slots = HashMap::new();
    let mut resolve = |ty| {
        if let Some(&resolved) = slots.get(&ty) {
            return Some(resolved);
        }
        let resolved = substitute(config, ty, generics, symbols, actives, span)?;
        slots.insert(ty, resolved);
        Some(resolved)
    };
    for (ty, _) in parameters {
        *ty = resolve(*ty)?;
    }
    if let Some(ty) = *returns {
        let resolved = resolve(ty)?;
        *returns = (!resolved.is_empty()).then_some(resolved);
    }
    Some(())
}
