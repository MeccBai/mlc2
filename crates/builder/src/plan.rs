//! File identity, import discovery and cycle-free build dependencies.
mod paths;
mod scan;
pub use scan::parse_editor_module;
mod using;

use crate::artifacts::Artifact;
use mlc_syntax::parser::out::TempModule;
pub use paths::{ImportResolver, import_candidate_directories, resolve_import};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

/// Bindings survive edits independently of a module's import list.
pub type ResolvedImports = HashMap<PathBuf, CachedNode>;

#[derive(Default)]
pub struct CachedNode {
    pub bindings: HashMap<Vec<String>, Option<PathBuf>>,
    pub source: Option<CachedSource>,
}

pub struct CachedSource {
    pub digest: String,
    pub imports: Vec<mlc_syntax::ImportModule>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TargetIndex(pub usize);

#[derive(Debug, Clone)]
pub enum TargetInput {
    Source {
        text: String,
        module: TempModule,
        /// Number of trailing declarations produced by target-side inject calls.
        generated: usize,
        docs: mlc_syntax::parser::documentation::DocPool,
        lines: mlc_syntax::lexer::LineTable,
    },
    Declaration(Box<Artifact>),
    Builtin(mlc_semantic::ast::builtins::BuiltinModule),
}

impl TargetInput {
    pub fn declaration_module(artifact: &Artifact) -> TempModule {
        artifact.templates.as_ref().map_or_else(
            || artifact.manifest.symbols.declarations(),
            |bundle| {
                bundle
                    .restore(&artifact.manifest.symbols)
                    .expect("validated template bundle")
            },
        )
    }

    pub fn configure_builtins(&self, config: &mut mlc_semantic::ast::config::Config) {
        config.set_builtin_module(match self {
            Self::Builtin(module) => Some(*module),
            _ => None,
        });
    }
}

#[derive(Debug, Clone)]
pub struct Target {
    pub project_source: bool,
    pub artifact_stems: Vec<PathBuf>,
    pub id: TargetIndex,
    pub file: PathBuf,
    pub module_name: String,
    pub input: TargetInput,
    pub usings: mlc_semantic::ast::symbols::UsingTable,
    /// Encoded host implementation prepared independently of target codegen.
    pub ctfe: Option<PathBuf>,
    pub imports: HashMap<Vec<String>, TargetIndex>,
    pub requires: Vec<TargetIndex>,
    pub reexports: Vec<TargetIndex>,
    pub supers: Vec<TargetIndex>,
}

#[derive(Debug, Clone)]
pub struct BuildPlan {
    pub check_config: crate::project::CheckConfig,
    pub strict: bool,
    pub triplet: Option<String>,
    pub entry: TargetIndex,
    pub targets: Vec<Target>,
    /// Dependencies precede consumers; ready nodes need no worker-side waiting.
    pub order: Vec<TargetIndex>,
}

impl BuildPlan {
    pub fn strict_for(&self, id: usize) -> bool {
        self.strict && self.targets[id].project_source
    }

    pub fn macro_context(&self) -> mlc_macros::MacroContext<'_> {
        use mlc_macros::{MacroContext, MacroTarget, TargetInput as MacroInput};
        MacroContext {
            targets: self
                .targets
                .iter()
                .map(|target| MacroTarget {
                    id: target.id.0,
                    module_name: &target.module_name,
                    file: &target.file,
                    usings: &target.usings,
                    input: match &target.input {
                        TargetInput::Source { text, lines, .. } => {
                            MacroInput::Source { text, lines }
                        }
                        TargetInput::Declaration(_) => MacroInput::Declaration,
                        TargetInput::Builtin(module) => MacroInput::Builtin(*module),
                    },
                    requires: target.requires.iter().map(|id| id.0).collect(),
                    visible_imports: self
                        .visible_imports(target.id)
                        .into_iter()
                        .map(|id| id.0)
                        .collect(),
                })
                .collect(),
            order: self.order.iter().map(|id| id.0).collect(),
        }
    }

    /// The owner's complete file dependency closure, including private imports.
    pub fn dependency_order(&self, owner: TargetIndex) -> Vec<TargetIndex> {
        let mut included = vec![false; self.targets.len()];
        let mut pending = vec![owner];
        while let Some(id) = pending.pop() {
            if !std::mem::replace(&mut included[id.0], true) {
                pending.extend_from_slice(&self.targets[id.0].requires);
            }
        }
        self.order
            .iter()
            .copied()
            .filter(|id| included[id.0])
            .collect()
    }

    pub fn visible_imports(&self, id: TargetIndex) -> std::collections::HashSet<TargetIndex> {
        let mut visible = std::collections::HashSet::new();
        let mut pending = self.targets[id.0].requires.clone();
        while let Some(dependency) = pending.pop() {
            if visible.insert(dependency) {
                pending.extend(&self.targets[dependency.0].reexports);
            }
        }
        visible
    }

    pub fn discover(
        entry: &Path,
        resolver: &ImportResolver,
    ) -> Result<Self, mlc_diagnostic::Report> {
        scan::discover(entry, resolver, None, None, None, None)
    }

    pub fn discover_with_paths(
        entry: &Path,
        paths: &crate::paths::PathResolver,
    ) -> Result<Self, mlc_diagnostic::Report> {
        scan::discover(entry, &paths.imports, Some(paths), None, None, None)
    }

    /// Read open documents by canonical path. Unsaved syntax never enters the build cache.
    pub fn discover_editor(
        entry: &Path,
        paths: &crate::paths::PathResolver,
        sources: &std::collections::HashMap<PathBuf, &str>,
    ) -> Result<Self, mlc_diagnostic::Report> {
        scan::discover(
            entry,
            &paths.imports,
            Some(paths),
            None,
            None,
            Some(sources),
        )
    }

    pub fn discover_cached(
        entry: &Path,
        paths: &crate::paths::PathResolver,
    ) -> Result<Self, mlc_diagnostic::Report> {
        Self::discover_incremental(entry, paths, None)
    }

    pub fn discover_incremental(
        entry: &Path,
        paths: &crate::paths::PathResolver,
        resolved: Option<&ResolvedImports>,
    ) -> Result<Self, mlc_diagnostic::Report> {
        Self::discover_with_cache(entry, paths, resolved, None)
    }

    pub fn discover_pipelined(
        entry: &Path,
        paths: &crate::paths::PathResolver,
        resolved: Option<&ResolvedImports>,
        batch: &crate::publication::Batch,
    ) -> Result<Self, mlc_diagnostic::Report> {
        Self::discover_with_cache(entry, paths, resolved, Some(batch))
    }

    fn discover_with_cache(
        entry: &Path,
        paths: &crate::paths::PathResolver,
        resolved: Option<&ResolvedImports>,
        batch: Option<&crate::publication::Batch>,
    ) -> Result<Self, mlc_diagnostic::Report> {
        let root = paths
            .build_root
            .join(".syntax")
            .join(crate::artifacts::FORMAT_VERSION.to_string());
        // All syntax entries in this scan share the same publication directory.
        std::fs::create_dir_all(&root).map_err(|e| format!("{}: {e}", root.display()))?;
        let cache = scan::SyntaxCache { root: &root, batch };
        scan::discover(
            entry,
            &paths.imports,
            Some(paths),
            Some(cache),
            resolved,
            None,
        )
    }
}
