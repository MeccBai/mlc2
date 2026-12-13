pub(in crate::ast) mod expression_lookup;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::arena::{FuncArena, FuncIndex, GenericIndex, TypeArena, TypeIndex};
use super::config::Config;
use super::function::FuncBody;
use super::generic::GenericRequire;

use crate::ast;
use crate::ast::{
    arena::{self, InterfaceArena, InterfaceIndex, get_ident},
    function::{FuncSymbol, Interface, InterfaceSymbol},
    generic::GenericTable,
    statement::Binding,
    types::CompileType::{Base, Enum, List, Ref, Unit},
    types::{BaseType, CompileType, EnumType, UnitType, base_type::DataType},
};

use crate::diagnostic::{
    error::{CompileError, ErrorHandle, ResolveError},
    ice::ice,
};
use crate::parser::out::{
    TempEnum, TempFunc, TempGeneric, TempInterface, TempUnit, TempUsing, TempVar,
};
use crate::parser::{TempGlobalStmt, TempModule};

#[derive(Debug, Clone, PartialEq)]
pub struct SymbolTable {
    pub(crate) functions_declared: bool,
    pub types: TypeArena,
    pub base_type_view: HashMap<usize, TypeIndex>,
    pub functions: FuncArena,
    pub interfaces: InterfaceArena,
    pub(crate) operator_interfaces:
        HashMap<(String, mlc_syntax::operators::Operator), Vec<(InterfaceIndex, bool)>>,
    pub generics: GenericTable,
    pub globals: HashMap<String, (usize, Rc<Binding>)>,
    pub(super) global_vars: HashSet<String>,
    pub global_initializers: Result<super::linear::GlobalInitializers, super::linear::EirError>,
    pub names: HashSet<String>,
    pub(crate) declaration_spans: HashMap<String, crate::parser::out::Span>,
    pub usings: HashMap<String, String>,
    pub exported_usings: HashSet<String>,
    pub function_instances: HashMap<FuncIndex, FuncBody>,
    pub interface_instances: HashMap<InterfaceIndex, Interface>,
}

impl SymbolTable {
    pub fn declaration_span(&self, name: &str) -> Option<crate::parser::out::Span> {
        self.declaration_spans.get(name).copied()
    }
    pub fn new() -> Self {
        Self::for_file(ast::config::FileId::new(0))
    }

    pub fn for_file(file_id: ast::config::FileId) -> Self {
        let (types, view) = TypeArena::new_for_file(file_id);
        Self {
            types,
            functions: FuncArena::for_file(file_id),
            functions_declared: false,
            interfaces: InterfaceArena::for_file(file_id),
            operator_interfaces: HashMap::new(),
            generics: GenericTable::for_file(file_id),
            globals: HashMap::new(),
            global_vars: HashSet::new(),
            global_initializers: Ok(Default::default()),
            names: HashSet::new(),
            declaration_spans: HashMap::new(),
            usings: HashMap::new(),
            exported_usings: HashSet::new(),
            base_type_view: view,
            function_instances: HashMap::new(),
            interface_instances: HashMap::new(),
        }
    }

    pub fn get_base(&self, data: DataType, bits: usize, signed: bool) -> TypeIndex {
        let index = BaseType::to_index(data, bits, signed);
        match self.base_type_view.get(&index) {
            Some(&ty_index) => ty_index,
            None => ice("Base type not found in type arena."),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnumBool<T, F> {
    True(T),
    False(F),
}

mod concat;
mod declarations;
pub use concat::ConcatError;
pub(crate) mod export;
mod import;
pub use export::{ExportSymbol, ExportTable};
pub use import::ImportModule;
mod frame;
mod globals;
pub(crate) mod owner;
mod package;
mod path;
mod resolution;
pub use frame::{ContextBinding, ScopeFrame, StatementContext, SupperScopeType};
pub use package::PackageSymbolTable;
pub use path::{PATH_SEARCH_ORDER, PathSymbol, PathSymbolKind};
pub use resolution::{Resolution, ResolveContext, ResolveScope};
