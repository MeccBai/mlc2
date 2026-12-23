use crate::ast::config::Config;
use crate::parser::out::{Span, TempEnum};

pub type EnumType = mlc_type::EnumType<super::CompilerTypes>;
pub trait EnumBinding: Sized {
    fn new(config: &Config, prototype: TempEnum, underlying: crate::ast::TypeIndex)
    -> (Self, Span);
}
impl EnumBinding for EnumType {
    fn new(
        config: &Config,
        prototype: TempEnum,
        underlying: crate::ast::TypeIndex,
    ) -> (Self, Span) {
        let name_span = prototype.name_span;
        (
            Self {
                propagate: prototype.propagate,
                name: config.symbol_name(&prototype.name),
                exported: prototype.visibility == crate::parser::out::TempVisibility::Export,
                underlying,
                values: Vec::new(),
                variants: prototype
                    .variants
                    .into_iter()
                    .map(|(name, _)| name)
                    .collect(),
            },
            name_span,
        )
    }
}
