//! Generic declarations and unresolved type projections.
use crate::{
    FileId, FuncIndex, GenericIndex, InterfaceIndex, TypeIndex, UnitIndex,
    arena::NamedArena,
    signature::{FuncSymbol, InterfaceSymbol},
    unit::UnitType,
};
use mlc_syntax::parser::out::{Spanned, TempType};
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bound<Id, Ty> {
    pub id: Id,
    pub args: Vec<Ty>,
    pub syntax: Vec<Spanned<TempType>>,
    pub receiver_slot: Option<u32>,
    pub argument_owner: Option<FileId>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Projection {
    pub associated: Option<String>,
    pub args: bool,
    pub types: Vec<TypeIndex>,
    pub allow_void: bool,
}
impl Projection {
    pub fn associated_owner(&self) -> Option<(TypeIndex, &str)> {
        Some((*self.types.first()?, self.associated.as_deref()?))
    }

    pub fn callable_owner(&self) -> Option<TypeIndex> {
        self.associated
            .is_none()
            .then(|| self.types.first().copied())
            .flatten()
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenericParameter {
    pub bound: Option<Bound<GenericIndex, TypeIndex>>,
    pub projection: Option<Projection>,
    pub type_pack: bool,
    pub name: String,
}

impl GenericParameter {
    pub fn empty(name: String) -> Self {
        Self {
            bound: None,
            name,
            projection: None,
            type_pack: false,
        }
    }
}

pub type UnitArena = NamedArena<UnitType, UnitIndex>;

#[derive(Debug, Clone, PartialEq)]
pub struct GenericTable {
    pub parameters: GenericArena,
    pub units: UnitArena,
    pub functions: FuncArena,
    pub interfaces: InterfaceArena,
}

impl GenericTable {
    pub fn new() -> Self {
        Self::for_file(FileId::new(1))
    }

    pub fn for_file(file_id: FileId) -> Self {
        Self {
            parameters: GenericArena::for_file(file_id),
            units: UnitArena::for_file(file_id),
            functions: FuncArena::for_file(file_id),
            interfaces: InterfaceArena::for_file(file_id),
        }
    }
}
pub type GenericArena = NamedArena<GenericParameter, GenericIndex>;
pub type FuncArena = NamedArena<FuncSymbol, FuncIndex>;
pub type InterfaceArena = NamedArena<InterfaceSymbol, InterfaceIndex>;
