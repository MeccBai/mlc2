use super::{Callee, LinearBody};
use crate::ast::{attribute::FuncAttribute, symbols::SymbolLookup};

pub(in crate::ast) fn check(body: &LinearBody, symbols: &dyn SymbolLookup) -> bool {
    body.tail_returns(|callee| match callee {
        Callee::Function(index) => symbols
            .get_function_regular(*index)
            .attributes
            .contains(&FuncAttribute::Abort),
        Callee::Interface(index) => symbols
            .get_interface_regular(*index)
            .attributes
            .contains(&FuncAttribute::Abort),
        _ => false,
    })
}
