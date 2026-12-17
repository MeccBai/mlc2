//! Shared semantic stages. Each client chooses its module order, diagnostics
//! and cache policy. All exports must precede body analysis.
use crate::plan::{BuildPlan, TargetIndex, TargetInput};
use mlc_core::ast::{
    AbstractSyntaxTree,
    config::{Config, FileId, TargetLayout},
    symbols::PackageSymbolTable,
};
use mlc_diagnostic::{error::ErrorHandle, warning::WarningHandle};
use mlc_syntax::parser::out::TempModule;

pub struct Pipeline<'a> {
    pub plan: &'a BuildPlan,
    pub layout: TargetLayout,
}

impl Pipeline<'_> {
    pub fn export(
        &self,
        package: &mut PackageSymbolTable,
        id: TargetIndex,
        module: TempModule,
        file: String,
        release: bool,
        configure: impl FnOnce(&mut Config),
    ) -> AbstractSyntaxTree {
        let target = &self.plan.targets[id.0];
        let owner = FileId::from_target(id.0);
        let mut config = Config::new(
            owner,
            vec![],
            target.module_name.clone(),
            file.clone(),
            ErrorHandle::new(file.clone()),
            WarningHandle::new(file),
        );
        config.set_target_layout(self.layout);
        config.ctfe_worker = package.ctfe_worker;
        config.release_build = release;
        target.input.configure_builtins(&mut config);
        if let TargetInput::Source { lines, .. } = &target.input {
            config.set_source_lines(lines.clone());
        }
        configure(&mut config);
        package.set_imports(
            owner,
            self.plan
                .visible_imports(id)
                .into_iter()
                .map(|id| FileId::from_target(id.0)),
        );
        let mut ast = AbstractSyntaxTree::new(config, module, target.usings.clone());
        ast.export(package);
        if !ast.config.is_poisoned()
            && !package.ctfe_worker
            && let TargetInput::Declaration(artifact) = &target.input
        {
            artifact.manifest.symbols.summary.install(package, owner);
        }
        ast
    }

    /// Native clients reuse prebuilt function bodies. Indexed analysis and
    /// the host worker still need the complete syntax available to them.
    pub fn analyze(&self, package: &mut PackageSymbolTable, ast: &mut AbstractSyntaxTree) {
        let id = ast.config.file_id().target_index();
        if ast.config.is_poisoned() {
            return;
        }
        if package.ctfe_worker
            || ast.config.semantic.is_some()
            || matches!(self.plan.targets[id].input, TargetInput::Source { .. })
        {
            ast.analysis(package);
        } else if ast.has_globals() {
            ast.analysis_globals(package);
        }
    }
}
