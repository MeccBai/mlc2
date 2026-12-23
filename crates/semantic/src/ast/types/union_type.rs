use crate::ast::symbols::SymbolLookup;
use crate::ast::{TypeIndex, config::Config, symbols::Resolution};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::Span;

pub type UnionType = mlc_type::UnionType<super::CompilerTypes>;
pub(super) fn validate(
    variant: &UnionType,
    config: &mut Config,
    symbols: &dyn SymbolLookup,
    span: Span,
) {
    let mut seen = std::collections::HashSet::new();
    for candidate in &variant.candidates {
        if !candidate.is_generic(symbols) && !seen.insert(candidate.format(symbols)) {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::InvalidUnion {
                    reason: format!("Duplicate union candidate: {}", candidate.format(symbols)),
                }),
                span,
            );
            return;
        }
    }
}
