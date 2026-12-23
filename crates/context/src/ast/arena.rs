pub use mlc_core::{
    arena::{Ident, NamedArena},
    index::{ArenaIndex, FuncIndex, GenericIndex, InterfaceIndex, TypeIndex},
};
pub use mlc_symbols::ArenaStore;
pub fn get_ident(name: &String) -> Ident {
    name.clone()
}

pub use mlc_core::generic::{FuncArena, GenericArena, InterfaceArena};
pub use mlc_symbols::types::TypeArena;
