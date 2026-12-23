//! Signature-local reference slots. Unmarked signatures relate every input to every output.
use super::{
    TypeIndex,
    types::{CompilerTypes, TypeLookup},
};
pub use mlc_core::contract::{Contract, Marks};
pub fn carries(ty: TypeIndex, types: &(impl TypeLookup + ?Sized)) -> bool {
    mlc_type::carries::<CompilerTypes>(ty, types)
}
