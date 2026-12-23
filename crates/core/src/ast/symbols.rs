pub mod active;
mod workers;
pub(crate) use workers::Request;
pub use workers::Workers;
pub(in crate::ast) mod resolver;
pub(in crate::ast) mod type_resolution;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::arena::{FuncArena, FuncIndex, GenericIndex, TypeArena, TypeIndex};
use super::config::Config;
use super::function::FuncBody;
use super::generic::GenericParameter;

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
    declarations: Arc<DeclarationTable>,
    pub types: TypeArena,
    pub functions: FuncArena,
    pub interfaces: InterfaceArena,
    pub generics: GenericTable,
    pub exported_globals: HashSet<String>,
    pub purity: std::collections::BTreeMap<String, bool>,
    pub ctfe_eligibility: std::collections::BTreeMap<String, bool>,
    pub globals: HashMap<String, (usize, Arc<Binding>)>,
    pub global_initializers: Result<super::linear::GlobalInitializers, super::linear::EirError>,
    pub instances: InstanceTable,
}

/// Declaration metadata is read-only to consumers, including instance resolution.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DeclarationTable {
    pub(crate) capabilities: HashMap<GenericIndex, super::constraints::Declaration>,
    pub(crate) specializations: super::specialization::Table,
    pub tables: std::collections::BTreeMap<String, crate::ast::dispatch::Table>,
    pub names: HashSet<String>,
    pub(crate) declaration_spans: HashMap<String, crate::parser::out::Span>,
    pub usings: UsingTable,
    pub exported_usings: HashSet<String>,
    pub(crate) operator_interfaces:
        HashMap<(String, mlc_syntax::operators::Operator), Vec<(InterfaceIndex, bool)>>,
    pub base_type_view: HashMap<usize, TypeIndex>,
    pub(crate) functions_declared: bool,
    pub(crate) function_templates: HashMap<FuncIndex, Arc<super::function::TemplateBody>>,
    pub(crate) interface_templates: HashMap<InterfaceIndex, Arc<super::function::TemplateBody>>,
    frozen: bool,
}

impl DeclarationTable {
    pub fn function_records(&self) -> impl Iterator<Item = super::linear::FunctionRecord<'_>> {
        use super::linear::{FunctionRecord, ReleaseAdapter};
        self.tables.values().flat_map(|table| {
            let count_field = (table.policy.as_deref() == Some("Mem")).then_some(2);
            table.rows.iter().map(move |row| FunctionRecord {
                exported: table.exported,
                name: &row.name,
                methods: &row.methods,
                release: row.resource.map(|ty| ReleaseAdapter { ty, count_field }),
            })
        })
    }
}

impl std::ops::Deref for SymbolTable {
    type Target = DeclarationTable;
    fn deref(&self) -> &Self::Target {
        &self.declarations
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct InstanceTable {
    pub(crate) keys:
        HashMap<ast::function::instantiate::InstanceKey, ast::function::instantiate::InstanceIndex>,
    pub functions: HashMap<FuncIndex, FuncBody>,
    pub interfaces: HashMap<InterfaceIndex, Interface>,
}

impl SymbolTable {
    pub(super) fn declarations_mut(&mut self) -> &mut DeclarationTable {
        assert!(
            !self.declarations.frozen,
            "cannot modify frozen declaration metadata"
        );
        Arc::get_mut(&mut self.declarations).expect("exclusive declaration phase")
    }
    pub(super) fn freeze_declarations(&mut self) {
        self.declarations_mut().frozen = true;
        self.functions.freeze();
        self.interfaces.freeze();
        self.types.freeze();
        self.generics.functions.freeze();
        self.generics.interfaces.freeze();
        self.generics.units.freeze();
        self.generics.parameters.freeze();
    }

    pub fn declaration_span(&self, name: &str) -> Option<crate::parser::out::Span> {
        self.declaration_spans.get(name).copied()
    }
    pub fn new() -> Self {
        Self::for_file(ast::config::FileId::new(1))
    }

    pub fn for_file(file_id: ast::config::FileId) -> Self {
        Self::from_types(TypeArena::for_file(file_id))
    }
    pub(super) fn from_types(arena: TypeArena) -> Self {
        let file_id = arena.file_id();
        let (types, view) = TypeArena::initialize(arena);
        Self {
            types,
            functions: FuncArena::for_file(file_id),
            interfaces: InterfaceArena::for_file(file_id),
            generics: GenericTable::for_file(file_id),
            globals: HashMap::new(),
            exported_globals: HashSet::new(),
            purity: Default::default(),
            ctfe_eligibility: Default::default(),
            global_initializers: Ok(Default::default()),
            declarations: Arc::new(DeclarationTable {
                base_type_view: view,
                ..Default::default()
            }),
            instances: InstanceTable::default(),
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
mod using;
pub use concat::ConcatError;
pub use using::{UsingExpander, UsingTable};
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
