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
pub use frame::ScopeFrame;

mod tables;
pub use tables::Declarations;

mod control;
pub use control::ScopeControl;
pub mod interface;
pub mod path;
pub mod table;
pub mod types;
pub use types::TypeArena;
mod export;
pub mod statement;
pub use export::ExportSymbol;
mod name;
pub mod resolution;
pub mod target;
pub use name::SymbolName;
pub mod site;
