//! Type resolution and constant evaluation for EIR.
use crate::ast::TypeIndex;

mod arithmetic;
pub(crate) mod constant_value;
pub(crate) mod generics;
pub(crate) mod numeric;
pub(crate) mod resolve;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueCategory {
    Value,
    Place { mutable: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Inferred {
    pub ty: TypeIndex,
    pub category: ValueCategory,
}
