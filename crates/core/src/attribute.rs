use crate::builtin::Builtin;
use mlc_syntax::operators::Operator;
#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub enum FuncAttribute {
    NoWarning,
    Unlock,
    Unsafe,
    Empty,
    Cabi,
    Abort,
    Interrupt(String),
    Ffi,
    Builtin(Builtin),
    Operator(Operator),
}
#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq)]
pub enum UnitAttribute {
    Async,
    Atomic,
    Unsafe,
    Empty,
    Cabi,
}

impl FuncAttribute {
    pub fn uses_c_abi(&self) -> bool {
        matches!(self, Self::Cabi | Self::Ffi)
    }
}
