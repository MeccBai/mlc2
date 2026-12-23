use crate::ast::{Config, TypeIndex, symbols::Resolution};
use crate::parser::out::{Spanned, TempType};
use mlc_symbols::statement::EmptyContext;
pub use mlc_symbols::statement::TypeContext;

pub fn resolve_type(
    config: &mut Config,
    temp: Spanned<TempType>,
    symbols: &mut dyn Resolution,
    context: Option<&dyn TypeContext>,
) -> Option<TypeIndex> {
    resolve_type_with_bindings(config, temp, symbols, context.unwrap_or(&EmptyContext))
}

pub fn resolve_type_with_bindings(
    config: &mut Config,
    temp: Spanned<TempType>,
    symbols: &mut dyn Resolution,
    bindings: &dyn TypeContext,
) -> Option<TypeIndex> {
    let span = temp.1;
    let ty = crate::ast::type_application::resolve_type(config, temp, symbols, bindings);
    if let Some(ty) = ty {
        crate::ast::semantic::type_occurrence(config, span, ty, symbols);
    }
    ty
}
