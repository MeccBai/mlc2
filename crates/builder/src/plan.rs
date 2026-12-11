//! File identity, import discovery and cycle-free build dependencies.
mod paths;
mod scan;
use crate::artifacts::Manifest;
use mlc_syntax::parser::out::TempModule;
pub use paths::ImportResolver;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TargetIndex(pub usize);

#[derive(Debug, Clone)]
pub enum TargetInput {
    Source {
        text: String,
        module: TempModule,
        docs: mlc_syntax::parser::documentation::DocPool,
        lines: mlc_syntax::lexer::LineTable,
    },
    Declaration(Manifest),
    Builtin(mlc_core::ast::builtins::BuiltinModule),
}

#[derive(Debug, Clone)]
pub struct Target {
    pub artifact_stems: Vec<PathBuf>,
    pub id: TargetIndex,
    pub file: PathBuf,
    pub module_name: String,
    pub input: TargetInput,
    pub imports: HashMap<Vec<String>, TargetIndex>,
    pub requires: Vec<TargetIndex>,
    pub reexports: Vec<TargetIndex>,
    pub supers: Vec<TargetIndex>,
}

#[derive(Debug, Clone)]
pub struct BuildPlan {
    pub triplet: Option<String>,
    pub entry: TargetIndex,
    pub targets: Vec<Target>,
    /// Dependencies precede consumers; ready nodes need no worker-side waiting.
    pub order: Vec<TargetIndex>,
}

impl BuildPlan {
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
        scan::discover(entry, resolver, None)
    }

    pub fn discover_with_paths(
        entry: &Path,
        paths: &crate::paths::PathResolver,
    ) -> Result<Self, mlc_diagnostic::Report> {
        scan::discover(entry, &paths.imports, Some(paths))
    }
}
