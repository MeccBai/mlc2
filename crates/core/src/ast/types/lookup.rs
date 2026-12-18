use super::CompileType;
use crate::ast::config::TargetLayout;
use crate::ast::linear::{Callee, ReturnSource};
use crate::ast::{TypeArena, TypeIndex, arena::ArenaStore, symbols::SymbolTable};

/// Resolve each nested index in its own file arena.
pub trait TypeLookup {
    fn unlocks(&self, _callee: &Callee) -> bool {
        false
    }
    /// Parameter origins whose loans can reach the result. None means unknown.
    fn return_sources(&self, _callee: &Callee) -> Option<&[ReturnSource]> {
        None
    }
    fn target_layout(&self) -> TargetLayout;
    fn get_type(&self, index: TypeIndex) -> &CompileType;
}

/// Structural types share the package pool. Nominal types keep their declaration file.
pub trait TypeStorage: TypeLookup {
    fn insert_type(&mut self, name: String, ty: CompileType) -> TypeIndex;
}

impl TypeStorage for TypeArena {
    fn insert_type(&mut self, name: String, ty: CompileType) -> TypeIndex {
        self.insert(name, ty)
    }
}

impl TypeLookup for SymbolTable {
    fn target_layout(&self) -> TargetLayout {
        self.types.layout
    }
    fn get_type(&self, index: TypeIndex) -> &CompileType {
        self.types.get(index)
    }
}

impl TypeLookup for crate::ast::symbols::PackageSymbolTable {
    fn unlocks(&self, callee: &Callee) -> bool {
        matches!(callee,Callee::Interface(id) if self.get_interface(*id,false).attributes.contains(&crate::ast::attribute::FuncAttribute::Unlock))
    }
    fn return_sources(&self, callee: &Callee) -> Option<&[ReturnSource]> {
        match callee {
            Callee::Function(id) => self.function_sources.get(id),
            Callee::Interface(id) => self.interface_sources.get(id),
            _ => None,
        }
        .map(Vec::as_slice)
    }
    fn target_layout(&self) -> TargetLayout {
        self.arenas().target_layout()
    }
    fn get_type(&self, index: TypeIndex) -> &CompileType {
        crate::ast::symbols::PackageSymbolTable::get_type(self, index)
    }
}

impl<T: TypeLookup + ?Sized> TypeLookup for &mut T {
    fn unlocks(&self, callee: &Callee) -> bool {
        (**self).unlocks(callee)
    }
    fn return_sources(&self, callee: &Callee) -> Option<&[ReturnSource]> {
        (**self).return_sources(callee)
    }
    fn target_layout(&self) -> TargetLayout {
        (**self).target_layout()
    }
    fn get_type(&self, index: TypeIndex) -> &CompileType {
        (**self).get_type(index)
    }
}

impl<T: TypeStorage + ?Sized> TypeStorage for &mut T {
    fn insert_type(&mut self, name: String, ty: CompileType) -> TypeIndex {
        (**self).insert_type(name, ty)
    }
}

impl TypeLookup for TypeArena {
    fn target_layout(&self) -> TargetLayout {
        self.layout
    }
    fn get_type(&self, index: TypeIndex) -> &CompileType {
        self.get(index)
    }
}

impl TypeLookup for ArenaStore<SymbolTable> {
    fn target_layout(&self) -> TargetLayout {
        self.iter()
            .find(|(id, _)| *id != crate::ast::config::FileId::TYPES)
            .map(|(_, file)| file.types.layout)
            .unwrap_or_default()
    }
    fn get_type(&self, index: TypeIndex) -> &CompileType {
        self.get(index.file_id())
            .expect("registered type arena")
            .types
            .get(index)
    }
}

#[cfg(test)]
mod tests;
