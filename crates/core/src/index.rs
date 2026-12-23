//! Stable, typed identities shared independently of declaration storage.
use crate::FileId;
use std::{fmt, marker::PhantomData};

pub struct ArenaIndex<T> {
    file_id: FileId,
    index: usize,
    _marker: PhantomData<fn() -> T>,
}

impl<T> fmt::Debug for ArenaIndex<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ArenaIndex({:?}, {})", self.file_id, self.index)
    }
}

impl<T> PartialEq for ArenaIndex<T> {
    fn eq(&self, other: &Self) -> bool {
        self.file_id == other.file_id && self.index == other.index
    }
}

impl<T> Eq for ArenaIndex<T> {}

impl<T> std::hash::Hash for ArenaIndex<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.index.hash(state);
        self.file_id.hash(state);
    }
}

impl<T> Copy for ArenaIndex<T> {}

impl<T> Clone for ArenaIndex<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> ArenaIndex<T> {
    fn new(file_id: FileId, index: usize) -> Self {
        Self {
            file_id,
            index,
            _marker: PhantomData,
        }
    }

    pub fn empty() -> Self {
        Self::new(FileId::new(usize::MAX), usize::MAX)
    }

    pub fn is_empty(self) -> bool {
        self.index == usize::MAX
    }

    pub fn file_id(self) -> FileId {
        self.file_id
    }
}

impl<T> crate::arena::Index for ArenaIndex<T> {
    fn new(file: FileId, index: usize) -> Self {
        Self::new(file, index)
    }
    fn file_id(self) -> FileId {
        self.file_id
    }
    fn raw(self) -> usize {
        self.index
    }
}
pub enum TypeTag {}
pub type TypeIndex = ArenaIndex<TypeTag>;
pub enum GenericTag {}
pub type GenericIndex = ArenaIndex<GenericTag>;
pub enum FuncTag {}
pub type FuncIndex = ArenaIndex<FuncTag>;
pub enum InterfaceTag {}
pub type InterfaceIndex = ArenaIndex<InterfaceTag>;
pub enum UnitTag {}
pub type UnitIndex = ArenaIndex<UnitTag>;
