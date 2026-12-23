//! Per-file frozen declarations and mutable instance tables.
//! Semantic bodies remain opaque to the storage layer.
use crate::{Declarations, ScopeControl, UsingTable, types::TypeArena};
use mlc_core::{
    BaseType, CompilerTypes, DataType, FileId, FuncIndex, GenericIndex, InterfaceIndex, Lookup,
    Storage, TargetLayout, TypeIndex, UnitIndex,
    binding::Binding,
    generic::{FuncArena, GenericParameter, GenericTable, InterfaceArena},
    ir::ElirError,
    signature::{FuncSymbol, InterfaceSymbol},
    unit::UnitType,
};
use mlc_diagnostic::ice::ice;
use mlc_instance::signature::{InstanceIndex, InstanceKey};
use mlc_syntax::parser::out::Span;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fmt::Debug,
    sync::Arc,
};

type CompileType = mlc_core::CompileType<CompilerTypes>;
type FunctionType = mlc_core::FunctionType<CompilerTypes>;
type DispatchTable = mlc_core::dispatch::Table<GenericIndex, TypeIndex, InterfaceIndex>;
type Declaration = mlc_gsir::constraints::Declaration<GenericIndex>;
type Operators = HashMap<(String, mlc_syntax::operators::Operator), Vec<(InterfaceIndex, bool)>>;

/// Values stored with a module but built by the frontend.
pub trait TableModel: Copy + Default + Debug + PartialEq + 'static {
    type Config: crate::FileConfig + Debug;
    type Callable: Copy;
    type FuncBody: Clone + Debug + PartialEq;
    type Interface: Clone + Debug + PartialEq;
    type TemplateBody: Debug + PartialEq;
    type Specializations: Default + Clone + Debug + PartialEq;
    type Initializers: Default + Clone + Debug + PartialEq;
}
/// Constant record of callable addresses with an optional drop adapter.
pub struct FunctionRecord<'a> {
    pub exported: bool,
    pub name: &'a str,
    pub methods: &'a [InterfaceIndex],
    pub release: Option<ReleaseAdapter>,
}
pub struct ReleaseAdapter {
    pub ty: TypeIndex,
    pub count_field: Option<usize>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct SymbolTable<M: TableModel> {
    declarations: Declarations<DeclarationTable<M>>,
    pub types: TypeArena,
    pub functions: FuncArena,
    pub interfaces: InterfaceArena,
    pub generics: GenericTable,
    pub exported_globals: HashSet<String>,
    pub purity: BTreeMap<String, bool>,
    pub ctfe_eligibility: BTreeMap<String, bool>,
    pub globals: HashMap<String, (usize, Arc<Binding>)>,
    pub global_initializers: Result<M::Initializers, ElirError>,
    pub instances: mlc_instance::InstanceTable<M::FuncBody, M::Interface>,
}

// Bind the model, not the body, when deriving Clone and Default.
// Workers share frozen templates through Arc and never clone their contents.
type Templates<I, M> = HashMap<I, Arc<<M as TableModel>::TemplateBody>>;

/// Declaration metadata is read-only to consumers, including instance resolution.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DeclarationTable<M: TableModel> {
    pub capabilities: HashMap<GenericIndex, Declaration>,
    pub specializations: M::Specializations,
    pub tables: BTreeMap<String, DispatchTable>,
    pub names: HashSet<String>,
    pub declaration_spans: HashMap<String, Span>,
    pub usings: UsingTable,
    pub exported_usings: HashSet<String>,
    pub operator_interfaces: Operators,
    pub base_type_view: HashMap<usize, TypeIndex>,
    pub functions_declared: bool,
    pub function_templates: Templates<FuncIndex, M>,
    pub interface_templates: Templates<InterfaceIndex, M>,
}
impl<M: TableModel> DeclarationTable<M> {
    pub fn function_records(&self) -> impl Iterator<Item = FunctionRecord<'_>> {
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

impl<M: TableModel> std::ops::Deref for SymbolTable<M> {
    type Target = DeclarationTable<M>;
    fn deref(&self) -> &Self::Target {
        &self.declarations
    }
}

impl<M: TableModel> SymbolTable<M> {
    pub fn declarations_mut(&mut self) -> &mut DeclarationTable<M> {
        self.declarations.edit()
    }
    pub fn freeze_declarations(&mut self) {
        self.declarations.freeze();
        self.functions.freeze();
        self.interfaces.freeze();
        self.types.freeze();
        self.generics.functions.freeze();
        self.generics.interfaces.freeze();
        self.generics.units.freeze();
        self.generics.parameters.freeze();
    }

    pub fn declaration_span(&self, name: &str) -> Option<Span> {
        self.declaration_spans.get(name).copied()
    }
    pub fn new() -> Self {
        Self::for_file(FileId::new(1))
    }

    pub fn for_file(file_id: FileId) -> Self {
        Self::from_types(TypeArena::for_file(file_id))
    }
    pub fn from_types(arena: TypeArena) -> Self {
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
            declarations: Declarations::new(DeclarationTable {
                base_type_view: view,
                ..Default::default()
            }),
            instances: Default::default(),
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

impl<M: TableModel> SymbolTable<M> {
    pub fn owns_global(&self, variable: &Arc<Binding>) -> bool {
        let local_name = variable.name.rsplit("::").next().unwrap_or(&variable.name);
        self.globals
            .get(&variable.name)
            .or_else(|| self.globals.get(local_name))
            .is_some_and(|(_, global)| Arc::ptr_eq(global, variable))
    }

    pub fn ordered_globals(&self) -> Vec<&Arc<Binding>> {
        let mut globals: Vec<_> = self.globals.iter().collect();
        globals.sort_by_key(|(name, (order, _))| (*order, *name));
        globals
            .into_iter()
            .map(|(_, (_, variable))| variable)
            .collect()
    }
}
impl<M: TableModel> SymbolTable<M> {
    /// Workers inherit published identities but keep fresh bodies and initializers.
    pub fn worker_view(&self) -> Self {
        Self {
            declarations: self.declarations.clone(),
            types: self.types.clone(),
            functions: self.functions.clone(),
            interfaces: self.interfaces.clone(),
            generics: self.generics.clone(),
            exported_globals: self.exported_globals.clone(),
            globals: self.globals.clone(),
            instances: self.instances.worker(),
            global_initializers: Ok(Default::default()),
            purity: self.purity.clone(),
            ctfe_eligibility: self.ctfe_eligibility.clone(),
        }
    }
    pub fn view(&self) -> FileView<'_, M> {
        FileView(self)
    }
    pub fn edit(&mut self) -> FileEdit<'_, M> {
        FileEdit(self)
    }
}
impl<M: TableModel> Lookup<CompilerTypes> for SymbolTable<M> {
    fn target_layout(&self) -> TargetLayout {
        self.types.layout
    }
    fn get_type(&self, index: TypeIndex) -> &CompileType {
        self.types.get(index)
    }
}
impl<M: TableModel> Storage<CompilerTypes> for SymbolTable<M> {
    fn insert_type(&mut self, name: String, ty: CompileType) -> TypeIndex {
        self.types.insert(name, ty)
    }
}
impl<M: TableModel> ScopeControl for SymbolTable<M> {}

mod access;
pub use access::{FileEdit, FileView};

#[cfg(test)]
mod tests;
