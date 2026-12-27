//! File registration, visibility and publication. No semantic evaluation occurs here.
use crate::{ArenaStore, ResolveScope, UsingTable};
use mlc_core::FileId;
use mlc_syntax::parser::out::Span;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

pub trait Symbol: Copy + Eq {
    fn file_id(self) -> FileId;
    fn is_type(self) -> bool;
    fn is_type_or_template(self) -> bool {
        self.is_type()
    }
}
pub trait FileConfig: Clone {
    fn file_id(&self) -> FileId;
    fn symbol_prefix(&self) -> String;
    fn symbol_name(&self, name: &str) -> String {
        crate::SymbolName::member(&self.symbol_prefix(), name)
    }
}
pub trait Module {
    type Symbol: Symbol;
    type Config: FileConfig;
    fn valid(&self, symbol: Self::Symbol) -> bool;
    fn usings(&self) -> &UsingTable;
    fn exported_usings(&self) -> &HashSet<String>;
    fn declared(&self, name: &str) -> bool;
    fn type_symbol(&self, name: &String) -> Option<Self::Symbol>;
    fn spans(&self) -> &HashMap<String, Span>;
}
/// References into the package, not a copy of independently indexed entities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportTable<S> {
    pub file_id: FileId,
    pub searchable: HashMap<String, S>,
    pub inner: HashMap<String, S>,
}

impl<S: Copy> ExportTable<S> {
    pub fn empty(file_id: FileId) -> Self {
        Self {
            file_id,
            searchable: HashMap::new(),
            inner: HashMap::new(),
        }
    }

    /// Private declarations are only available in their defining file.
    pub fn lookup(&self, name: &str, caller: FileId) -> Option<S> {
        self.searchable.get(name).copied().or_else(|| {
            (caller == self.file_id)
                .then(|| self.inner.get(name).copied())
                .flatten()
        })
    }

    pub fn insert(&mut self, name: String, symbol: S, exported: bool) {
        if exported {
            self.searchable.insert(name, symbol);
        } else {
            self.inner.insert(name, symbol);
        }
    }
}

#[derive(Debug)]
pub struct PackageSymbolTable<M: Module> {
    pub arenas: ArenaStore<M>,
    pub names: Arc<HashMap<String, FileId>>,
    pub configs: Arc<HashMap<FileId, M::Config>>,
    pub modules_by_name: Arc<HashMap<String, FileId>>,
    pub exports: Arc<HashMap<FileId, ExportTable<M::Symbol>>>,
    pub aliases: Arc<HashMap<String, (String, FileId)>>,
    pub searchable: Arc<HashMap<String, M::Symbol>>,
    scopes: Arc<HashMap<FileId, ResolveScope>>,
}
impl<M: Module> PackageSymbolTable<M> {
    pub fn with_arenas(arenas: ArenaStore<M>) -> Self {
        Self {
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
    pub fn fork(&self, arenas: ArenaStore<M>) -> Self {
        Self {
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
    pub fn set_imports(&mut self, current: FileId, imports: impl IntoIterator<Item = FileId>) {
        Arc::make_mut(&mut self.scopes).insert(current, ResolveScope::new(current, imports));
    }

    pub fn resolve_scope(&self, current: FileId) -> ResolveScope {
        self.scopes
            .get(&current)
            .cloned()
            .unwrap_or_else(|| ResolveScope::new(current, []))
    }

    pub fn lookup_in(&self, name: &str, scope: &ResolveScope) -> Option<M::Symbol> {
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
                    .filter(|symbol| !symbol.is_type() || self.local_type_name(scope.current, name))
            })
            .or_else(|| {
                // Only the alias needs to be visible to the caller. An intermediate
                // module may re-export a symbol from a non-re-exported import.
                let (target, owner) = if let Some(target) = self
                    .file(scope.current)
                    .and_then(|file| file.usings().get(name))
                {
                    (target, scope.current)
                } else {
                    let (target, owner) = self.aliases.get(name)?;
                    if !scope.imports.contains(owner) {
                        return None;
                    }
                    (target, *owner)
                };
                self.lookup(target, owner)
                    .or_else(|| self.file(owner)?.type_symbol(target))
            })
    }

    pub fn visible_type_name(&self, owner: FileId, name: &str) -> Option<String> {
        let scope = self.resolve_scope(owner);
        let visible = |path: &str| {
            self.lookup_in(path, &scope)
                .is_some_and(Symbol::is_type_or_template)
        };
        if visible(name) || self.declared_file(name) == Some(owner) {
            return Some(name.to_owned());
        }
        // UsingTable contains terminal names. Choose a stable spelling for the host signature.
        self.file(owner)?
            .usings()
            .iter()
            .filter(|(_, target)| target.as_str() == name)
            .map(|(alias, _)| alias)
            .chain(
                self.aliases
                    .iter()
                    .filter(|(_, (target, file))| target == name && scope.imports.contains(file))
                    .map(|(alias, _)| alias),
            )
            .filter(|alias| visible(alias))
            .min()
            .cloned()
    }
    pub fn local_type_name(&self, current: FileId, name: &str) -> bool {
        !name.contains("::")
            || self.file(current).is_some_and(|file| file.declared(name))
            || self
                .config(current)
                .is_some_and(|config| name.starts_with(&format!("{}::", config.symbol_prefix())))
    }

    pub fn file(&self, id: FileId) -> Option<&M> {
        self.arenas.get(id)
    }

    pub fn arenas(&self) -> &ArenaStore<M> {
        &self.arenas
    }
    pub fn file_mut(&mut self, id: FileId) -> Option<&mut M>
    where
        M: Clone,
    {
        self.arenas.get_mut(id)
    }

    /// Check the entire batch before reserving any name across files.
    pub fn claim_names(&mut self, id: FileId) -> Result<(), (String, Span)> {
        let file = self.arenas.get(id).expect("registered file");
        let mut declarations: Vec<_> = file.spans().iter().collect();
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

    pub fn config(&self, id: FileId) -> Option<&M::Config> {
        self.configs.get(&id)
    }

    pub fn lookup(&self, name: &str, caller: FileId) -> Option<M::Symbol> {
        self.searchable.get(name).copied().or_else(|| {
            self.exports
                .get(&caller)
                .and_then(|table| table.inner.get(name).copied())
        })
    }

    pub fn update_config(&mut self, config: &M::Config) {
        if !self.configs.contains_key(&config.file_id()) {
            Arc::make_mut(&mut self.modules_by_name)
                .insert(config.symbol_prefix(), config.file_id());
        }
        Arc::make_mut(&mut self.configs).insert(config.file_id(), config.clone());
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConcatError {
    DuplicateSymbol(String),
    UnknownFile(FileId),
    InvalidExport(String),
}

impl<M: Module> PackageSymbolTable<M> {
    /// Attach an export index to arenas already owned by this package.
    /// Repeating publication of the same source symbol is allowed.
    pub fn concat(&mut self, table: ExportTable<M::Symbol>) -> Result<(), ConcatError> {
        let id = table.file_id;
        if !self.configs.contains_key(&id) {
            return Err(ConcatError::UnknownFile(id));
        }
        let file = self.file(id).ok_or(ConcatError::UnknownFile(id))?;
        for (name, symbol) in table.searchable.iter().chain(&table.inner) {
            let valid = file.valid(*symbol);
            if !valid {
                return Err(ConcatError::InvalidExport(name.clone()));
            }
            if self
                .searchable
                .get(name)
                .is_some_and(|existing| existing != symbol)
            {
                return Err(ConcatError::DuplicateSymbol(name.clone()));
            }
        }
        let aliases: Vec<_> = file
            .exported_usings()
            .iter()
            .filter_map(|name| {
                file.usings()
                    .get(name)
                    .map(|target| (name.clone(), (target.clone(), id)))
            })
            .collect();
        std::sync::Arc::make_mut(&mut self.aliases).retain(|_, (_, owner)| *owner != id);
        std::sync::Arc::make_mut(&mut self.aliases).extend(aliases);
        std::sync::Arc::make_mut(&mut self.searchable).retain(|_, symbol| symbol.file_id() != id);
        std::sync::Arc::make_mut(&mut self.searchable).extend(table.searchable.clone());
        std::sync::Arc::make_mut(&mut self.exports).insert(id, table);
        Ok(())
    }
}
