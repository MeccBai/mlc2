use super::{ExportSymbol, ExportTable, SymbolTable};
use crate::ast::{
    arena::{ArenaStore, FuncIndex, GenericIndex, InterfaceIndex, TypeIndex},
    config::{Config, FileId},
    function::{FuncSymbol, InterfaceSymbol},
    generic::{GenericParameter, UnitIndex},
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
    imported_data: Arc<std::collections::HashSet<String>>,
    pub ctfe_worker: bool,
    pub(super) package: mlc_symbols::PackageSymbolTable<SymbolTable>,
}

impl Default for PackageSymbolTable {
    fn default() -> Self {
        Self::new()
    }
}

impl PackageSymbolTable {
    /// Resolution needs imported signatures, bindings and cached instance
    /// identities. Previously generated bodies remain with the coordinator.
    pub fn worker_view(&self) -> Self {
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
                instances: file.instances.worker(),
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
            completed_instances: Vec::new(),
            imported_data: Default::default(),
            ctfe_worker: false,
            package: mlc_symbols::PackageSymbolTable::with_arenas(arenas),
        }
    }

    pub fn register(&mut self, id: FileId) -> Result<(), FileId> {
        let pool = self.file(FileId::TYPES).unwrap().types.pool.clone();
        self.arenas.register(
            id,
            SymbolTable::from_types(crate::ast::TypeArena::with_pool(id, pool)),
        )
    }

    pub fn resolve_context(&mut self, current: FileId) -> super::ResolveContext<'_> {
        let scope = self.resolve_scope(current);
        super::ResolveContext::new(self, scope)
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

    #[cfg(test)]
    pub(crate) fn take_file(&mut self, id: FileId) -> SymbolTable {
        self.arenas.remove(id).expect("registered test file")
    }
}

impl std::ops::Deref for PackageSymbolTable {
    type Target = mlc_symbols::PackageSymbolTable<SymbolTable>;
    fn deref(&self) -> &Self::Target {
        &self.package
    }
}
impl std::ops::DerefMut for PackageSymbolTable {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.package
    }
}
impl mlc_symbols::FileConfig for Config {
    fn file_id(&self) -> FileId {
        self.file_id()
    }
    fn symbol_prefix(&self) -> String {
        self.symbol_prefix()
    }
}
