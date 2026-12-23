use super::{
    GenericIndex, TypeIndex, config::Config, function::InstantiationActives, ops::*,
    symbols::Resolution,
};
use mlc_syntax::parser::out::Span;
use std::collections::HashMap;
pub fn substitute(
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
