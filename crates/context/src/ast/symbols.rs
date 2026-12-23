mod workers;
pub use workers::Workers;
pub use workers::{Request, claim};
pub mod resolver;
pub mod type_resolution;

use super::linear::CompilerModel;
pub use mlc_symbols::statement::EnumBool;
impl mlc_symbols::table::TableModel for CompilerModel {
    type Config = super::Config;
    type Callable = super::linear::Callable;
    type FuncBody = super::function::FuncBody;
    type Interface = super::function::Interface;
    type TemplateBody = super::function::TemplateBody;
    type Initializers = super::linear::GlobalInitializers;
    type Specializations = super::specialization::Table;
}
pub type SymbolTable = mlc_symbols::table::SymbolTable<CompilerModel>;
pub type DeclarationTable = mlc_symbols::table::DeclarationTable<CompilerModel>;
pub type InstanceTable =
    mlc_instance::InstanceTable<super::function::FuncBody, super::function::Interface>;
pub type FileView<'a> = mlc_symbols::table::FileView<'a, CompilerModel>;
pub type FileEdit<'a> = mlc_symbols::table::FileEdit<'a, CompilerModel>;

pub use mlc_symbols::{UsingExpander, UsingTable};

mod import;
pub use mlc_symbols::ExportSymbol;
pub type ExportTable = mlc_symbols::ExportTable<ExportSymbol>;
pub use import::ImportModule;

pub mod owner;
mod package;
mod path;
mod resolution;
pub use mlc_symbols::statement::{
    BindingLookup, ContextBinding, EnvironmentLookup, FlowContext, ScopeFrame, StatementContext,
    StatementScope, StatementView, SupperScopeType,
};
pub use package::PackageSymbolTable;
pub use path::{PATH_SEARCH_ORDER, PathSymbol, PathSymbolKind};
pub use resolution::{
    InferenceContext, InstanceProvider, Resolution, ResolveContext, ResolveScope, ScopeControl,
    SymbolLookup, SymbolStorage,
};
