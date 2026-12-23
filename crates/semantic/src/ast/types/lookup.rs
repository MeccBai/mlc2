use super::CompileType;
use crate::ast::config::TargetLayout;
use crate::ast::{generic::UnitIndex, types::UnitType};

use crate::ast::{TypeArena, TypeIndex, arena::ArenaStore, symbols::SymbolTable};

use super::CompilerTypes;
use mlc_type::{Lookup, Storage};
pub trait TypeLookup: Lookup<CompilerTypes> {}
impl<T: Lookup<CompilerTypes> + ?Sized> TypeLookup for T {}
pub trait TypeStorage: TypeLookup + Storage<CompilerTypes> {}
impl<T: Storage<CompilerTypes> + ?Sized> TypeStorage for T {}
impl Storage<CompilerTypes> for TypeArena {
    fn insert_type(&mut self, name: String, ty: CompileType) -> TypeIndex {
        self.insert(name, ty)
    }
}

impl Lookup<CompilerTypes> for SymbolTable {
    fn target_layout(&self) -> TargetLayout {
        self.types.layout
    }
    fn get_type(&self, index: TypeIndex) -> &CompileType {
        self.types.get(index)
    }
}

impl Lookup<CompilerTypes> for crate::ast::symbols::PackageSymbolTable {
    fn template(&self, index: UnitIndex) -> Option<&UnitType> {
        Some(self.get_generic_unit(index))
    }
    fn target_layout(&self) -> TargetLayout {
        self.arenas().target_layout()
    }
    fn get_type(&self, index: TypeIndex) -> &CompileType {
        crate::ast::symbols::PackageSymbolTable::get_type(self, index)
    }
}

impl Lookup<CompilerTypes> for TypeArena {
    fn target_layout(&self) -> TargetLayout {
        self.layout
    }
    fn get_type(&self, index: TypeIndex) -> &CompileType {
        self.get(index)
    }
}

#[cfg(test)]
mod tests;
