//! Package storage, worker snapshots and scoped resolution.
use crate::{
    ArenaStore, ExportSymbol, ResolveScope, ScopeControl,
    resolution::{InstanceProvider, SymbolLookup, SymbolStorage, interfaces},
    table::{FileEdit, FileView, SymbolTable, TableModel},
};
use mlc_core::{
    CompilerTypes, FileId, FuncIndex, GenericIndex, InterfaceIndex, Lookup, TargetLayout,
    TypeIndex, UnitIndex,
    generic::GenericParameter,
    signature::{FuncSymbol, InterfaceSymbol},
    unit::UnitType,
};
use mlc_instance::{InstanceWorkers as Workers, signature::InstanceKey};
use std::{collections::HashMap, sync::Arc};
type CompileType = mlc_core::CompileType<CompilerTypes>;
/// Sparse lowering view. Unchanged symbols keep borrowing the semantic arena.
#[derive(Debug, Default)]
struct Linkage {
    functions: HashMap<FuncIndex, FuncSymbol>,
    interfaces: HashMap<InterfaceIndex, InterfaceSymbol>,
}

#[derive(Debug)]
pub struct TargetSymbols<M: TableModel> {
    claims: Option<Workers>,
    linkage: Option<Linkage>,
    completed_instances: Vec<M::Callable>,
    imported_data: Arc<std::collections::HashSet<String>>,
    pub ctfe_worker: bool,
    package: crate::PackageSymbolTable<SymbolTable<M>>,
}

impl<M: TableModel> Default for TargetSymbols<M> {
    fn default() -> Self {
        Self::new()
    }
}

impl<M: TableModel> TargetSymbols<M> {
    /// Resolution needs imported signatures, bindings and cached instance
    /// identities. Previously generated bodies remain with the coordinator.
    pub fn worker_view(&self) -> Self {
        let mut arenas = ArenaStore::new();
        for (id, file) in self.arenas.iter() {
            let view = file.worker_view();
            arenas.register(id, view).unwrap();
        }
        self.with_worker_arenas(arenas)
    }

    fn with_worker_arenas(&self, arenas: ArenaStore<SymbolTable<M>>) -> Self {
        Self {
            claims: self.claims.clone(),
            linkage: None,
            completed_instances: Vec::new(),
            imported_data: self.imported_data.clone(),
            ctfe_worker: self.ctfe_worker,
            package: self.package.fork(arenas),
        }
    }
    pub fn import_shared_data(&mut self, file: FileId) {
        let symbols = self
            .package
            .arenas
            .get(file)
            .expect("registered shared module");
        Arc::make_mut(&mut self.imported_data).extend(
            symbols
                .function_records()
                .filter(|r| r.exported)
                .map(|r| r.name.to_owned()),
        );
    }

    pub fn imports_data(&self, name: &str) -> bool {
        self.imported_data.contains(name)
    }

    pub fn take_completed_instances(&mut self) -> Vec<M::Callable> {
        std::mem::take(&mut self.completed_instances)
    }

    pub fn new() -> Self {
        let mut arenas = ArenaStore::new();
        arenas
            .register(FileId::TYPES, SymbolTable::for_file(FileId::TYPES))
            .unwrap();
        Self {
            linkage: None,
            claims: None,
            completed_instances: Vec::new(),
            imported_data: Default::default(),
            ctfe_worker: false,
            package: crate::PackageSymbolTable::with_arenas(arenas),
        }
    }

    pub fn register(&mut self, id: FileId) -> Result<(), FileId> {
        let types = self.file(FileId::TYPES).unwrap().types.sibling(id);
        self.arenas.register(id, SymbolTable::from_types(types))
    }

    pub fn resolve_context(&mut self, current: FileId) -> ResolveContext<'_, M> {
        let scope = self.resolve_scope(current);
        ResolveContext::new(self, scope)
    }

    pub fn get_type(&self, index: TypeIndex) -> &CompileType {
        mlc_core::Lookup::get_type(self.arenas(), index)
    }
    /// Install only after qualification of all modules succeeds.
    pub fn install_linkage(
        &mut self,
        functions: HashMap<FuncIndex, FuncSymbol>,
        interfaces: HashMap<InterfaceIndex, InterfaceSymbol>,
    ) {
        self.linkage = Some(Linkage {
            functions,
            interfaces,
        });
    }

    pub fn get_function(&self, index: FuncIndex, generic: bool) -> &FuncSymbol {
        if !generic
            && let Some(symbol) = self.linkage.as_ref().and_then(|l| l.functions.get(&index))
        {
            return symbol;
        }
        let file = self
            .file(index.file_id())
            .expect("registered function arena");
        if generic {
            file.generics.functions.get(index)
        } else {
            file.functions.get(index)
        }
    }
    pub fn get_interface(&self, index: InterfaceIndex, generic: bool) -> &InterfaceSymbol {
        if !generic
            && let Some(symbol) = self.linkage.as_ref().and_then(|l| l.interfaces.get(&index))
        {
            return symbol;
        }
        let file = self
            .file(index.file_id())
            .expect("registered interface arena");
        if generic {
            file.generics.interfaces.get(index)
        } else {
            file.interfaces.get(index)
        }
    }
    pub fn get_generic(&self, index: GenericIndex) -> &GenericParameter {
        self.file(index.file_id())
            .expect("registered generic arena")
            .generics
            .parameters
            .get(index)
    }

    pub fn get_generic_unit(&self, index: UnitIndex) -> &UnitType {
        self.file(index.file_id())
            .expect("registered unit arena")
            .generics
            .units
            .get(index)
    }
}

impl<M: TableModel> std::ops::Deref for TargetSymbols<M> {
    type Target = crate::PackageSymbolTable<SymbolTable<M>>;
    fn deref(&self) -> &Self::Target {
        &self.package
    }
}
impl<M: TableModel> std::ops::DerefMut for TargetSymbols<M> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.package
    }
}
impl<M: TableModel> Lookup<CompilerTypes> for TargetSymbols<M> {
    fn template(&self, index: UnitIndex) -> Option<&UnitType> {
        Some(self.get_generic_unit(index))
    }
    fn target_layout(&self) -> TargetLayout {
        self.arenas().target_layout()
    }
    fn get_type(&self, index: TypeIndex) -> &CompileType {
        TargetSymbols::get_type(self, index)
    }
}
pub struct ResolveContext<'a, M: TableModel> {
    package: &'a mut TargetSymbols<M>,
    scope: ResolveScope,
}
impl<'a, M: TableModel> ResolveContext<'a, M> {
    pub fn new(package: &'a mut TargetSymbols<M>, scope: ResolveScope) -> Self {
        assert!(
            package.file(scope.current).is_some(),
            "registered current file"
        );
        Self { package, scope }
    }
    pub fn scope(&self) -> &ResolveScope {
        &self.scope
    }
}
impl<M: TableModel> mlc_core::Lookup<CompilerTypes> for ResolveContext<'_, M> {
    fn target_layout(&self) -> TargetLayout {
        self.current_symbols().target_layout()
    }
    fn get_type(&self, index: TypeIndex) -> &CompileType {
        self.package.get_type(index)
    }
}
impl<M: TableModel> mlc_core::Storage<CompilerTypes> for ResolveContext<'_, M> {
    fn insert_type(&mut self, name: String, ty: CompileType) -> TypeIndex {
        self.edit_symbols().insert_type(name, ty)
    }
}
impl<M: TableModel> SymbolLookup<M> for ResolveContext<'_, M> {
    fn declaration_file(&self, name: &str) -> Option<FileId> {
        self.package.declared_file(name)
    }
    fn imports_file(&self, file: FileId) -> bool {
        self.scope.visible().imports.contains(&file)
    }
    fn visible_type_name(&self, owner: FileId, name: &str) -> Option<String> {
        self.package.visible_type_name(owner, name)
    }
    fn associated_interface(&self, owner: TypeIndex, name: &str) -> Option<InterfaceIndex> {
        use crate::interface::Lookup;
        interfaces(self).associated(
            name,
            self.scope.is_definition_site(),
            || {
                let ty = self.get_type(owner).unqualified(self).format(self);
                self.package.declared_file(&ty).unwrap_or(owner.file_id())
            },
            || match self.package.searchable.get(name) {
                Some(ExportSymbol::Interface {
                    index,
                    generic: false,
                }) => Some((*index, self.get_interface(*index, false).public)),
                _ => None,
            },
        )
    }

    fn current_symbols(&self) -> FileView<'_, M> {
        self.package
            .file(self.scope.current)
            .expect("registered current file")
            .view()
    }
    fn symbols_in(&self, file: FileId) -> FileView<'_, M> {
        self.package
            .file(file)
            .expect("registered indexed file")
            .view()
    }
    fn lookup_export(&self, name: &str) -> Option<ExportSymbol> {
        self.package.lookup_in(name, self.scope.visible())
    }
    fn local_type(&self, name: &str) -> Option<TypeIndex> {
        // Interning a qualified value must not accidentally expose the private
        // source type's name in a different file's declaration search space.
        self.package
            .local_type_name(self.scope.current, name)
            .then(|| self.current_symbols().type_by_name(&name.to_owned()))
            .flatten()
    }
    fn file_config(&self, file: FileId) -> Option<M::Config> {
        self.package.config(file).cloned()
    }
    fn lexical_symbols(&self) -> Option<(FileView<'_, M>, &M::Config)> {
        let file = self.scope.lexical()?.current;
        Some((self.symbols_in(file), self.package.config(file)?))
    }
}
impl<M: TableModel> SymbolStorage<M> for ResolveContext<'_, M> {
    fn edit_symbols(&mut self) -> FileEdit<'_, M> {
        self.package
            .file_mut(self.scope.current)
            .expect("registered current file")
            .edit()
    }
}
impl<M: TableModel> ScopeControl for ResolveContext<'_, M> {
    fn select_macro(&mut self, module: &str) -> Option<ResolveScope> {
        self.scope.select_macro(&self.package.package, module)
    }
    fn select_file(&mut self, file: FileId) -> Option<ResolveScope> {
        Some(self.scope.select_file(self.package.resolve_scope(file)))
    }
    fn restore_scope(&mut self, scope: ResolveScope) {
        self.scope.restore(scope);
    }
    fn select_definition_site(&mut self) -> Option<ResolveScope> {
        Some(self.scope.select_definition_site())
    }
}
impl<M: TableModel> InstanceProvider<M> for ResolveContext<'_, M> {
    fn request_instance(&self, key: &InstanceKey) -> mlc_instance::InstanceRequest {
        self.current_symbols()
            .request_instance(key, self.package.claims.as_ref())
    }
    fn instance_ready(&mut self, node: M::Callable) {
        self.package.completed_instances.push(node);
    }
}
pub trait InstanceOrder<M: TableModel> {
    fn sort_key(&self, symbols: &TargetSymbols<M>) -> (usize, String);
}
impl<M: TableModel> mlc_instance::Batch for TargetSymbols<M>
where
    Self: Send + Sync,
    M::Callable: InstanceOrder<M>,
{
    fn fork(&self) -> Self {
        self.with_worker_arenas(self.arenas.fork())
    }
    fn worker_batch(&self) -> Self {
        let mut batch = self.worker_view();
        batch.claims = Some(Workers::new(
            self.file(FileId::TYPES).unwrap().types.checkpoint(),
        ));
        for file in batch.arenas.values_mut() {
            file.functions.begin_workers();
            file.interfaces.begin_workers();
            file.types.begin_workers();
            file.generics.parameters.begin_workers();
            file.generics.units.begin_workers();
        }
        batch.arenas.begin_batch();
        batch
    }
    fn join_worker(&mut self, view: &mut Self) {
        self.completed_instances
            .append(&mut view.completed_instances);
        for (id, table) in view.package.arenas.edits() {
            let instances = &table.instances;
            if instances.keys.is_empty()
                && instances.functions.is_empty()
                && instances.interfaces.is_empty()
                && !table.functions.has_worker_changes()
                && !table.interfaces.has_worker_changes()
                && !table.types.has_worker_changes()
                && !table.generics.parameters.has_worker_changes()
                && !table.generics.units.has_worker_changes()
            {
                continue;
            }
            let dest = &mut self.file_mut(id).unwrap().instances;
            dest.join(std::mem::take(&mut table.instances));
        }
    }
    fn commit_workers(&mut self, mut batch: Self) -> bool {
        let workers = batch.claims.take().unwrap();
        if let Some(checkpoint) = workers.retry_from() {
            crate::TypeArena::rollback(
                self.arenas.values_mut().map(|file| &mut file.types),
                checkpoint,
            );
            return false;
        }
        let mut completed = batch.take_completed_instances();
        completed.sort_by_cached_key(|node| node.sort_key(&batch));
        self.completed_instances.extend(completed);
        // The coordinator can publish more files on the batch while forks
        // analyze its original snapshot. Only those original files have deltas.
        let previous = std::mem::replace(&mut self.package, batch.package);
        self.imported_data = batch.imported_data;
        let edits = std::mem::replace(&mut self.arenas, previous.arenas);
        edits.commit_into(&mut self.arenas, |file, updated| {
            let mut previous_file = std::mem::replace(file, updated);
            // Release the old segments before end_workers uses Arc::make_mut.
            previous_file
                .instances
                .commit(std::mem::take(&mut file.instances));
            std::mem::swap(&mut previous_file.instances, &mut file.instances);
            std::mem::swap(
                &mut previous_file.global_initializers,
                &mut file.global_initializers,
            );
            drop(previous_file);
            file.functions.end_workers();
            file.interfaces.end_workers();
            file.types.end_workers();
            file.generics.parameters.end_workers();
            file.generics.units.end_workers();
        });
        true
    }
}

impl<M: TableModel> TargetSymbols<M> {
    pub fn retry_workers(&self) {
        self.claims
            .as_ref()
            .expect("active worker batch")
            .request_retry();
    }
}
