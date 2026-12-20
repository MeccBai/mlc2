use super::{ExportSymbol, ExportTable, SymbolTable};
use crate::ast::{
    arena::{ArenaStore, FuncIndex, GenericIndex, InterfaceIndex, TypeIndex},
    config::{Config, FileId},
    function::{FuncSymbol, InterfaceSymbol},
    generic::{GenericRequire, UnitIndex},
    types::{CompileType, UnitType},
};

use std::{collections::HashMap, sync::Arc};

/// Sparse lowering view. Unchanged symbols keep borrowing the semantic arena.
#[derive(Debug, Default)]
struct Linkage {
    functions: HashMap<FuncIndex, FuncSymbol>,
    interfaces: HashMap<InterfaceIndex, InterfaceSymbol>,
}

#[derive(Debug)]
pub struct PackageSymbolTable {
    pub(super) claims: Option<super::Workers>,
    linkage: Option<Linkage>,
    pub(super) completed_instances: Vec<crate::ast::linear::Callable>,
    pub function_sources:
        std::collections::HashMap<FuncIndex, Vec<crate::ast::linear::ReturnSource>>,
    pub interface_sources:
        std::collections::HashMap<InterfaceIndex, Vec<crate::ast::linear::ReturnSource>>,
    imported_data: Arc<std::collections::HashSet<String>>,
    pub ctfe_worker: bool,
    pub(super) arenas: ArenaStore<SymbolTable>,
    pub(super) names: Arc<HashMap<String, FileId>>,
    pub(super) configs: Arc<HashMap<FileId, Config>>,
    pub(super) modules_by_name: Arc<HashMap<String, FileId>>,
    pub(super) exports: Arc<HashMap<FileId, ExportTable>>,
    pub(super) aliases: Arc<HashMap<String, (String, FileId)>>,
    pub(super) searchable: Arc<HashMap<String, ExportSymbol>>,
    scopes: Arc<HashMap<FileId, super::ResolveScope>>,
}

impl Default for PackageSymbolTable {
    fn default() -> Self {
        Self::new()
    }
}

impl PackageSymbolTable {
    /// Resolution needs imported signatures, bindings and cached instance
    /// identities. Previously generated bodies remain with the coordinator.
    pub(crate) fn worker_view(&self) -> Self {
        let mut arenas = ArenaStore::new();
        for (id, file) in self.arenas.iter() {
            let view = SymbolTable {
                declarations: file.declarations.clone(),
                types: file.types.clone(),
                functions: file.functions.clone(),
                interfaces: file.interfaces.clone(),
                generics: file.generics.clone(),
                exported_globals: file.exported_globals.clone(),
                globals: file.globals.clone(),
                instances: super::InstanceTable {
                    keys: file.instances.keys.clone(),
                    ..Default::default()
                },
                global_initializers: Ok(Default::default()),
                purity: file.purity.clone(),
                ctfe_eligibility: file.ctfe_eligibility.clone(),
            };
            arenas.register(id, view).unwrap();
        }
        Self {
            claims: self.claims.clone(),
            linkage: None,
            completed_instances: Vec::new(),
            function_sources: Default::default(),
            interface_sources: Default::default(),
            imported_data: self.imported_data.clone(),
            ctfe_worker: self.ctfe_worker,
            arenas,
            names: self.names.clone(),
            configs: self.configs.clone(),
            modules_by_name: self.modules_by_name.clone(),
            exports: self.exports.clone(),
            aliases: self.aliases.clone(),
            searchable: self.searchable.clone(),
            scopes: self.scopes.clone(),
        }
    }
    pub fn import_shared_data(&mut self, file: FileId) {
        let symbols = self.arenas.get(file).expect("registered shared module");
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

    pub fn take_completed_instances(&mut self) -> Vec<crate::ast::linear::Callable> {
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
            function_sources: Default::default(),
            completed_instances: Vec::new(),
            interface_sources: Default::default(),
            imported_data: Default::default(),
            ctfe_worker: false,
            arenas,
            names: Default::default(),
            configs: Default::default(),
            modules_by_name: Default::default(),
            exports: Default::default(),
            aliases: Default::default(),
            searchable: Default::default(),
            scopes: Default::default(),
        }
    }

    pub fn register(&mut self, id: FileId) -> Result<(), FileId> {
        let pool = self.file(FileId::TYPES).unwrap().types.pool.clone();
        self.arenas.register(
            id,
            SymbolTable::from_types(crate::ast::TypeArena::with_pool(id, pool)),
        )
    }

    pub fn set_imports(&mut self, current: FileId, imports: impl IntoIterator<Item = FileId>) {
        Arc::make_mut(&mut self.scopes).insert(current, super::ResolveScope::new(current, imports));
    }

    pub fn resolve_scope(&self, current: FileId) -> super::ResolveScope {
        self.scopes
            .get(&current)
            .cloned()
            .unwrap_or_else(|| super::ResolveScope::new(current, []))
    }

    pub fn resolve_context(&mut self, current: FileId) -> super::ResolveContext<'_> {
        let scope = self.resolve_scope(current);
        super::ResolveContext::new(self, scope)
    }

    pub fn lookup_in(&self, name: &str, scope: &super::ResolveScope) -> Option<ExportSymbol> {
        self.searchable
            .get(name)
            .copied()
            .filter(|symbol| {
                symbol.file_id() == scope.current || scope.imports.contains(&symbol.file_id())
            })
            .or_else(|| {
                self.exports
                    .get(&scope.current)
                    .and_then(|table| table.inner.get(name).copied())
                    .filter(|symbol| {
                        !matches!(symbol, ExportSymbol::Type(_))
                            || self.local_type_name(scope.current, name)
                    })
            })
            .or_else(|| {
                // Only the alias needs to be visible to the caller. An intermediate
                // module may re-export a symbol from a non-re-exported import.
                let (target, owner) = if let Some(target) = self
                    .file(scope.current)
                    .and_then(|file| file.usings.get(name))
                {
                    (target, scope.current)
                } else {
                    let (target, owner) = self.aliases.get(name)?;
                    if !scope.imports.contains(owner) {
                        return None;
                    }
                    (target, *owner)
                };
                self.lookup(target, owner).or_else(|| {
                    self.file(owner)?
                        .types
                        .get_by_name(target)
                        .map(ExportSymbol::Type)
                })
            })
    }

    pub(crate) fn local_type_name(&self, current: FileId, name: &str) -> bool {
        !name.contains("::")
            || self
                .file(current)
                .is_some_and(|file| file.names.contains(name))
            || self
                .config(current)
                .is_some_and(|config| name.starts_with(&format!("{}::", config.symbol_prefix())))
    }

    pub fn file(&self, id: FileId) -> Option<&SymbolTable> {
        self.arenas.get(id)
    }

    pub fn arenas(&self) -> &ArenaStore<SymbolTable> {
        &self.arenas
    }
    pub fn file_mut(&mut self, id: FileId) -> Option<&mut SymbolTable> {
        self.arenas.get_mut(id)
    }

    /// Check the entire batch before reserving any name across files.
    pub(crate) fn claim_names(
        &mut self,
        id: FileId,
    ) -> Result<(), (String, crate::parser::out::Span)> {
        let file = self.arenas.get(id).expect("registered file");
        let mut declarations: Vec<_> = file.declaration_spans.iter().collect();
        declarations.sort_by_key(|(_, span)| span.into_range().start);
        for (name, span) in &declarations {
            if self.names.get(*name).is_some_and(|owner| *owner != id) {
                return Err(((*name).clone(), **span));
            }
        }
        Arc::make_mut(&mut self.names)
            .extend(declarations.into_iter().map(|(name, _)| (name.clone(), id)));
        Ok(())
    }

    pub fn declared_file(&self, name: &str) -> Option<FileId> {
        self.names.get(name).copied()
    }

    pub fn config(&self, id: FileId) -> Option<&Config> {
        self.configs.get(&id)
    }

    pub fn lookup(&self, name: &str, caller: FileId) -> Option<ExportSymbol> {
        self.searchable.get(name).copied().or_else(|| {
            self.exports
                .get(&caller)
                .and_then(|table| table.inner.get(name).copied())
        })
    }

    pub(crate) fn update_config(&mut self, config: &Config) {
        if !self.configs.contains_key(&config.file_id()) {
            Arc::make_mut(&mut self.modules_by_name)
                .insert(config.symbol_prefix(), config.file_id());
        }
        Arc::make_mut(&mut self.configs).insert(config.file_id(), config.clone());
    }

    pub fn get_type(&self, index: TypeIndex) -> &CompileType {
        self.file(index.file_id())
            .expect("registered type arena")
            .types
            .get(index)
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
    pub fn get_generic(&self, index: GenericIndex) -> &GenericRequire {
        self.file(index.file_id())
            .expect("registered generic arena")
            .generics
            .requires
            .get(index)
    }

    pub fn get_generic_unit(&self, index: UnitIndex) -> &UnitType {
        self.file(index.file_id())
            .expect("registered unit arena")
            .generics
            .units
            .get(index)
    }

    #[cfg(test)]
    pub(crate) fn take_file(&mut self, id: FileId) -> SymbolTable {
        self.arenas.remove(id).expect("registered test file")
    }
}
