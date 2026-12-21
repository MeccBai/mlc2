use super::CompileType;
use crate::ast::config::TargetLayout;
use crate::ast::{contract::Contract, generic::UnitIndex, linear::Callee, types::UnitType};

pub struct Signature<'a> {
    pub contract: &'a Contract,
    pub receiver: Option<TypeIndex>,
    pub params: &'a [(TypeIndex, String)],
    pub result: Option<TypeIndex>,
}
use crate::ast::{TypeArena, TypeIndex, arena::ArenaStore, symbols::SymbolTable};

/// Resolve each nested index in its own file arena.
pub trait TypeLookup {
    fn unlocks(&self, _callee: &Callee) -> bool {
        false
    }
    fn signature(&self, _callee: &Callee) -> Option<Signature<'_>> {
        None
    }
    fn template(&self, _index: UnitIndex) -> Option<&UnitType> {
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
    fn signature(&self, callee: &Callee) -> Option<Signature<'_>> {
        Some(match callee {
            Callee::Function(id) | Callee::Indirect { signature: id, .. } => {
                let s = self.get_function(*id, false);
                Signature {
                    contract: &s.contract,
                    receiver: None,
                    params: &s.params,
                    result: s.ret_type,
                }
            }
            Callee::Interface(id) => {
                let s = self.get_interface(*id, false);
                Signature {
                    contract: &s.contract,
                    receiver: s.receiver_type,
                    params: &s.params,
                    result: s.ret_type,
                }
            }
            Callee::Builtin(_) => return None,
        })
    }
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

impl<T: TypeLookup + ?Sized> TypeLookup for &mut T {
    fn unlocks(&self, callee: &Callee) -> bool {
        (**self).unlocks(callee)
    }
    fn signature(&self, c: &Callee) -> Option<Signature<'_>> {
        (**self).signature(c)
    }
    fn template(&self, i: UnitIndex) -> Option<&UnitType> {
        (**self).template(i)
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
