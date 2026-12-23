//! Shared compiler model. No semantic analysis, inference or scheduling dependencies.
mod layout;
pub use layout::*;
pub mod base_type;
pub use base_type::{BaseType, DataType};
/// Assigned by the entry unit; also identifies the file's future arena.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileId(usize);

impl FileId {
    pub const TYPES: Self = Self(0);
    pub const fn from_target(index: usize) -> Self {
        Self(index + 1)
    }
    pub const fn target_index(self) -> usize {
        self.0
            .checked_sub(1)
            .expect("reserved type table has no build target")
    }

    pub const fn new(value: usize) -> Self {
        Self(value)
    }

    pub const fn index(self) -> usize {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TargetLayout {
    pub ptr_size: usize,
    pub ptr_align: usize,
}
impl Default for TargetLayout {
    fn default() -> Self {
        Self {
            ptr_size: std::mem::size_of::<usize>(),
            ptr_align: std::mem::align_of::<usize>(),
        }
    }
}

pub mod arena;
mod model;
pub mod pool;
pub use model::{CompileType, Lookup, MacroType, Model, Storage};

mod summary;
pub use summary::{Marks, SourceSummary, carries};
mod structure;
pub use structure::{EnumType, FunctionType, ListType, RefType, UnionType, UnitMember};
mod nominal;
pub use model::format_pack;
pub use nominal::UnitView;
pub mod binding;
pub mod builtin;
pub mod index;
pub mod ir;
pub mod signature;
pub use index::{FuncIndex, GenericIndex, InterfaceIndex, TypeIndex, UnitIndex};
pub mod attribute;
mod compiler;
pub mod constant;
pub mod contract;
pub mod dispatch;
pub mod statement;
pub mod unit;
pub use compiler::CompilerTypes;
pub mod generic;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Projection<T> {
    pub owner: T,
    pub ty: T,
    pub through_ref: bool,
    pub writable: bool,
}
