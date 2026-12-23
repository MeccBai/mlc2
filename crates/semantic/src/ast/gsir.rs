//! Specialization of generic signatures and bound, structured bodies.
//! A template uses parameter slots rather than per-instance variable ids.
//! No instance-local indices are written back to the template.

use super::{
    GenericIndex, TypeIndex, config::Config, function::InstantiationActives, symbols::Resolution,
};
use crate::ast::ops::*;
use crate::parser::out::Span;
use std::collections::HashMap;

mod body;
#[cfg(test)]
mod tests;
pub(super) mod verify;
pub(super) use body::body;
pub(crate) use mlc_gsir::Body;

pub(super) use mlc_context::ast::substitute::substitute;

pub(super) fn signature(
    config: &mut Config,
    parameters: &mut [(TypeIndex, String)],
    returns: &mut Option<TypeIndex>,
    generics: &HashMap<GenericIndex, TypeIndex>,
    symbols: &mut dyn Resolution,
    actives: &InstantiationActives,
    span: Span,
) -> Option<()> {
    mlc_gsir::specialize::signature(
        parameters,
        returns,
        |ty| substitute(config, ty, generics, symbols, actives, span),
        |ty| ty.is_empty(),
    )
}
