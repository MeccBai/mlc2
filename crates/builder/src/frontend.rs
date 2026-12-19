//! Shared semantic stages. Each client chooses its module order, diagnostics
//! and cache policy. All exports must precede body analysis.
use crate::plan::{BuildPlan, TargetIndex, TargetInput};
use crate::{artifacts::ReturnSources, eir, eir_sources};
use mlc_core::ast::{
    AbstractSyntaxTree, Function,
    config::{Config, FileId, TargetLayout},
    linear::Callable,
    symbols::PackageSymbolTable,
};
use mlc_diagnostic::{Report, error::ErrorHandle, warning::WarningHandle};
use mlc_syntax::parser::out::TempModule;
use std::collections::{HashMap, HashSet};

/// Policy differences stop at loading and body selection. All modes run
/// the same inference and mandatory checks on every body they produce.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Compile,
    Index,
}

pub struct Pipeline<'a> {
    mode: Mode,
    plan: &'a BuildPlan,
    layout: TargetLayout,
    instances: HashSet<Callable>,
}

impl<'a> Pipeline<'a> {
    pub fn new(plan: &'a BuildPlan, layout: TargetLayout, mode: Mode) -> Self {
        Self {
            plan,
            layout,
            mode,
            instances: HashSet::new(),
        }
    }

    /// The declaration belongs to the package's target triplet, even when its
    /// host sidecar is about to be used for constant evaluation.
    pub fn load(plan: &BuildPlan, triplet: &str) -> Result<HashMap<usize, TempModule>, Report> {
        let mut modules = HashMap::with_capacity(plan.order.len());
        for id in &plan.order {
            let target = &plan.targets[id.0];
            let module = match &target.input {
                TargetInput::Source { module, .. } => module.clone(),
                TargetInput::Builtin(module) => module.declarations(),
                TargetInput::Declaration(artifact) => {
                    let declared = &artifact.manifest.config.target;
                    if !declared.is_empty() && declared != triplet {
                        return Err(format!(
                            "{}: declaration target '{}' does not match '{}'",
                            target.file.display(),
                            declared,
                            triplet
                        )
                        .into());
                    }
                    TargetInput::declaration_module(artifact)
                }
            };
            modules.insert(id.0, module);
        }
        Ok(modules)
    }

    pub fn expand(
        plan: &BuildPlan,
        modules: &mut HashMap<usize, TempModule>,
        mode: Mode,
    ) -> Result<Vec<mlc_macros::MacroCallInfo>, String> {
        mlc_macros::expand_indexed(&plan.macro_context(), modules, mode == Mode::Index)
    }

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
            && let TargetInput::Declaration(artifact) = &target.input
        {
            artifact.manifest.symbols.summary.install(package, owner);
            if artifact.shared && !package.ctfe_worker {
                package.import_shared_data(owner);
            }
        }
        ast
    }

    /// Finish the semantic stages for one module before a consumer can use it.
    /// Source diagnostics stay on the AST. EIR diagnostics carry their own spans.
    pub fn analyze(
        &mut self,
        package: &mut PackageSymbolTable,
        ast: &mut AbstractSyntaxTree,
    ) -> Result<ReturnSources, Report> {
        let file = ast.config.file_id();
        let target = &self.plan.targets[file.target_index()];
        if ast.config.is_poisoned() {
            return Ok(ReturnSources::new());
        }
        if self.mode == Mode::Index || matches!(target.input, TargetInput::Source { .. }) {
            ast.analysis(package);
        } else if ast.has_globals() {
            ast.analysis_globals(package);
        } else {
            return Ok(ReturnSources::new());
        }
        if ast.config.is_poisoned() {
            return Ok(ReturnSources::new());
        }
        self.publish(package, Some((file, &ast.body)))
    }

    // Instantiation can add bodies to an already analyzed dependency.
    // Collect only new identities and keep the original EIR in its owner.
    fn publish(
        &mut self,
        package: &mut PackageSymbolTable,
        module: Option<(FileId, &[Function])>,
    ) -> Result<ReturnSources, Report> {
        let fresh: Vec<_> = package
            .take_completed_instances()
            .into_iter()
            .filter(|node| self.instances.insert(*node))
            .map(|node| node.instance(package.file(node.file()).unwrap()).unwrap())
            .collect();
        let mut bodies: Vec<_> = fresh.iter().collect();
        if let Some((_, functions)) = module {
            bodies.extend(functions.iter().filter(|f| !eir::is_instance(package, f)));
        }
        let path = |file: FileId| self.plan.targets[file.target_index()].file.as_path();
        let sources = eir_sources::infer(package, &bodies, path)?;
        let mut errors = Vec::new();
        if let Some((file, _)) = module
            && let Err(report) = eir::check_globals(package, file, path(file))
        {
            errors.extend(report.diagnostics);
        }
        for f in bodies {
            if let Err(report) = eir::check_function(f, package, path(Callable::of(f).file())) {
                errors.extend(report.diagnostics);
            }
        }
        if errors.is_empty() {
            Ok(sources)
        } else {
            Err(Report::new(errors))
        }
    }

    pub fn finish(mut self, package: &mut PackageSymbolTable) -> Result<HashSet<Callable>, Report> {
        // CTFE may request a concrete root after the last module.
        self.publish(package, None)?;
        Ok(self.instances)
    }
}
