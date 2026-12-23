use crate::ast::{
    config::{self, FileId},
    types::CompileType,
};
pub use mlc_core::{
    arena::{Ident, NamedArena},
    index::{ArenaIndex, FuncIndex, GenericIndex, InterfaceIndex, TypeIndex},
};
pub use mlc_symbols::ArenaStore;
use std::collections::HashMap;
pub fn get_ident(name: &String) -> Ident {
    name.clone()
}

mod types;
pub use mlc_core::generic::{FuncArena, GenericArena, InterfaceArena};
pub use types::TypeArena;
