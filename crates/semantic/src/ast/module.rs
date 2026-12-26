use super::{ExportTable, Function, ImportModule};
use crate::diagnostic::error::CompileError;
use crate::parser::{
    self, TempGlobalStmt, TempModule,
    out::{TempEnum, TempFunc, TempGeneric, TempInterface, TempUnit, TempUsing, TempVar},
};
use crate::{
    ast::{
        arena::{self, FuncIndex},
        config::Config,
        symbols::{self, EnumBool, PackageSymbolTable, SymbolTable, export},
    },
    diagnostic::error,
};
use std::collections::HashSet;
mod analysis;

mod declarations;
mod deferred;
mod global_initializer;
use deferred::DeferredDeclarations;

type PendingFunction = (
    EnumBool<FuncIndex, FuncIndex>,
    Option<parser::out::TempScope>,
);
type PendingInterface = (
    EnumBool<arena::InterfaceIndex, arena::InterfaceIndex>,
    Option<parser::out::TempScope>,
);

#[derive(Debug, Clone, PartialEq)]
pub(super) struct PendingBodies {
    globals: Vec<TempVar>,
    pub(super) functions: Vec<PendingFunction>,
    pub(super) interfaces: Vec<PendingInterface>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AbstractSyntaxTree {
    pub body: Vec<Function>,
    pub config: Config,
    declarations: Option<TempModule>,
    imports: Vec<ImportModule>,
    pending: Option<PendingBodies>,
    prepared: bool,
    usings: symbols::UsingTable,
    analyzed: bool,
    exported_types: HashSet<String>,
}

impl AbstractSyntaxTree {
    /// Retain syntax until imports are available for specialization.
    pub fn new(config: Config, temp_ast: TempModule, usings: symbols::UsingTable) -> Self {
        let imports = temp_ast
            .iter()
            .filter_map(|(stmt, _)| match stmt {
                TempGlobalStmt::Import(import) => Some(import.clone()),
                _ => None,
            })
            .collect();
        let exported_types = temp_ast
            .iter()
            .filter_map(|(stmt, _)| match stmt {
                TempGlobalStmt::Enum(v) if v.visibility == parser::out::TempVisibility::Export => {
                    Some(config.symbol_name(&v.name))
                }
                TempGlobalStmt::Unit(v) if v.visibility == parser::out::TempVisibility::Export => {
                    Some(config.symbol_name(&v.name))
                }
                _ => None,
            })
            .collect();
        Self {
            body: Vec::new(),
            config,
            declarations: Some(temp_ast),
            imports,
            pending: None,
            prepared: false,
            usings,
            analyzed: false,
            exported_types,
        }
    }

    pub fn requires(&self) -> &[ImportModule] {
        &self.imports
    }

    fn prepare(&mut self, package: &mut PackageSymbolTable) {
        if self.prepared || self.config.is_poisoned() {
            return;
        }
        self.prepared = true;
        let id = self.config.file_id();
        if package.register(id).is_err() {
            self.config.submit_error(
                CompileError::IllegalUse(
                    crate::diagnostic::error::IllegalUseError::DuplicateFileId,
                ),
                (0..0).into(),
            );
            return;
        }
        let mut module = self.declarations.take().expect("unprepared declarations");
        package.file_mut(id).unwrap().declarations_mut().usings = std::mem::take(&mut self.usings);
        super::specialization::prepare(
            &mut self.config,
            package,
            &mut module,
            &mut self.exported_types,
        );
        if self.config.is_poisoned() {
            return;
        }
        let declarations = DeferredDeclarations::new(module);
        let ordered = declarations.source_order();
        let symbols = package.file_mut(id).expect("registered file");
        symbols.types.layout = self.config.target_layout();
        symbols::collect_names(symbols, &mut self.config, ordered.into_iter());
        if self.config.is_poisoned() {
            return;
        }
        if let Err((name, span)) = package.claim_names(id) {
            self.config.submit_error(
                CompileError::IllegalUse(
                    crate::diagnostic::error::IllegalUseError::DuplicateSymbol { name },
                ),
                span,
            );
            return;
        }
        let mut symbols = package.resolve_context(id);
        self.pending = Some(declarations::parse(
            &mut self.config,
            &mut symbols,
            declarations.into_module(),
        ));
        if !self.config.is_poisoned() {
            package.file_mut(id).unwrap().freeze_declarations();
        }
        package.update_config(&self.config);
    }

    pub fn export(&mut self, package: &mut PackageSymbolTable) -> ExportTable {
        self.prepare(package);
        if self.config.is_poisoned() {
            return ExportTable::empty(self.config.file_id());
        }
        let table = export::collect(&self.config, package, &self.exported_types);
        if let Err(error) = package.concat(table.clone()) {
            let error = match error {
                symbols::ConcatError::DuplicateSymbol(name) => {
                    error::IllegalUseError::DuplicateSymbol { name }
                }
                _ => error::IllegalUseError::InvalidExportTable,
            };
            self.config
                .submit_error(CompileError::IllegalUse(error), (0..0).into());
            return ExportTable::empty(self.config.file_id());
        }
        table
    }

    pub fn has_globals(&self) -> bool {
        self.pending.as_ref().is_some_and(|p| !p.globals.is_empty())
    }

    /// Restore global bindings for imported declarations without compiling function bodies.
    pub fn analysis_globals(&mut self, package: &mut PackageSymbolTable) {
        self.prepare(package);
        if let Some(pending) = self.pending.as_mut() {
            let globals = std::mem::take(&mut pending.globals);
            let mut symbols = package.resolve_context(self.config.file_id());
            global_initializer::declare(&mut self.config, &mut symbols, globals);
        }
        package.update_config(&self.config);
    }

    pub fn analysis(&mut self, package: &mut PackageSymbolTable) {
        Self::analysis_batch(package, &mut [self]);
    }

    /// The caller supplies modules whose imported summaries are already published.
    pub fn analysis_batch(package: &mut PackageSymbolTable, modules: &mut [&mut Self]) {
        analysis::parse(package, modules, None);
    }

    pub fn analysis_pipelined(
        package: &mut PackageSymbolTable,
        modules: &mut [&mut Self],
        publish: &mut (dyn FnMut(&mut PackageSymbolTable) + Send),
    ) {
        analysis::parse(package, modules, Some(publish));
    }

    pub fn is_analyzed(&self) -> bool {
        self.analyzed
    }
}
