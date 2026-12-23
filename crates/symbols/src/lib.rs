//! Symbol scopes, declaration storage and lookup.
mod scope;
mod store;
mod using;
pub use scope::{PATH_SEARCH_ORDER, PathSymbolKind, ResolveScope};
pub use store::ArenaStore;
pub use using::{UsingExpander, UsingTable};
mod package;
pub use package::{ConcatError, ExportTable, FileConfig, Module, PackageSymbolTable, Symbol};
mod frame;
pub use frame::{Named, ScopeFrame};

mod tables;
pub use tables::Declarations;

mod control;
pub use control::ScopeControl;
pub mod interface;
pub mod path;
