use super::OperandSource;
use crate::ast::ops::*;
pub(in crate::ast) fn transfer(
    operand: &OperandSource,
    source: super::TypeIndex,
    target: Option<super::TypeIndex>,
    symbols: &dyn crate::ast::symbols::SymbolLookup,
) -> Option<super::Transfer> {
    use super::Transfer;
    use crate::ast::types::CompileType;
    let target = target?;
    if source.is_empty() || matches!(operand, OperandSource::Todo { .. }) {
        return None;
    }
    if mlc_eir::move_source(operand) && target.has_res(symbols) && source.has_res(symbols) {
        return Some(Transfer::Move { ty: source });
    }
    match (
        symbols.get_type(target).unqualified(symbols),
        symbols.get_type(source).unqualified(symbols),
    ) {
        (CompileType::Ref(destination), CompileType::Ref(source))
            if !destination.ownership && source.ownership =>
        {
            Some(Transfer::RefCopy {
                ty: target,
                mutable: destination.mut_base,
            })
        }
        _ => None,
    }
}
