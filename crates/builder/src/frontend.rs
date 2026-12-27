//! Shared semantic stages. Each client chooses its module order, diagnostics
//! and cache policy. Publish dependency signatures before analyzing consumers.
use crate::elir;
#[cfg(test)]
mod tests;
mod trace;
use crate::plan::{BuildPlan, TargetIndex, TargetInput};
use mlc_diagnostic::{Report, error::ErrorHandle, warning::WarningHandle};
use mlc_semantic::ast::{
    AbstractSyntaxTree, Function,
    config::{Config, FileId, GlobalConfig, TargetLayout},
    linear::Callable,
    symbols::PackageSymbolTable,
};
use mlc_syntax::parser::out::TempModule;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};

/// Policy differences stop at loading and body selection. All modes run
/// the same inference and mandatory checks on every body they produce.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Compile,
    Index,
}

/// Owned, package-independent work. Commit in build-plan order.
pub struct PreparedDeclaration {
    id: TargetIndex,
    imports: Vec<FileId>,
    ast: AbstractSyntaxTree,
}

pub struct Pipeline<'a> {
    mode: Mode,
    plan: &'a BuildPlan,
    layout: TargetLayout,
    instances: HashSet<Callable>,
}

#[derive(Clone, Copy)]
enum Body<'a> {
    Function(&'a Function),
    Globals(FileId),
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
        Self::load_with(plan, triplet, |_, module| module.clone())
    }

    pub fn load_with(
        plan: &BuildPlan,
        triplet: &str,
        source: impl Fn(TargetIndex, &TempModule) -> TempModule,
    ) -> Result<HashMap<usize, TempModule>, Report> {
        let mut modules = HashMap::with_capacity(plan.order.len());
        for id in &plan.order {
            let target = &plan.targets[id.0];
            let module = match &target.input {
                TargetInput::Source { module, .. } => source(*id, module),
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
    ) -> Result<mlc_macros::Expansion, String> {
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
        let prepared =
            self.prepare_declaration(id, module, file, release, package.ctfe_worker, configure);
        self.publish_declaration(package, prepared)
    }

    pub fn prepare_declaration(
        &self,
        id: TargetIndex,
        module: TempModule,
        file: String,
        release: bool,
        ctfe_worker: bool,
        configure: impl FnOnce(&mut Config),
    ) -> PreparedDeclaration {
        let target = &self.plan.targets[id.0];
        let owner = FileId::from_target(id.0);
        let mut config = GlobalConfig::for_file(
            owner,
            vec![],
            target.module_name.clone(),
            file.clone(),
            ErrorHandle::new(file.clone()),
            WarningHandle::new(file),
        );
        config.set_target_layout(self.layout);
        config.set_ctfe_worker(ctfe_worker);
        config.set_release_build(release);
        target.input.configure_builtins(&mut config);
        if let TargetInput::Source { lines, .. } = &target.input {
            config.set_source_lines(lines.clone());
        }
        configure(&mut config);
        PreparedDeclaration {
            id,
            imports: self
                .plan
                .visible_imports(id)
                .into_iter()
                .map(|id| FileId::from_target(id.0))
                .collect(),
            ast: AbstractSyntaxTree::new(config, module, target.usings.clone()),
        }
    }

    pub fn publish_declaration(
        &self,
        package: &mut PackageSymbolTable,
        prepared: PreparedDeclaration,
    ) -> AbstractSyntaxTree {
        let PreparedDeclaration {
            id,
            imports,
            mut ast,
        } = prepared;
        let owner = FileId::from_target(id.0);
        let target = &self.plan.targets[id.0];
        package.set_imports(owner, imports);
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
    /// Source diagnostics stay on the AST. ELIR diagnostics carry their own spans.
    pub fn analyze(
        &mut self,
        package: &mut PackageSymbolTable,
        ast: &mut AbstractSyntaxTree,
    ) -> Result<(), Report> {
        self.analyze_modules(package, &mut [ast])
    }

    /// All dependencies of the supplied modules must already be available.
    /// Commit semantic workers before reading ELIR and completed instances.
    pub fn analyze_modules(
        &mut self,
        package: &mut PackageSymbolTable,
        modules: &mut [&mut AbstractSyntaxTree],
    ) -> Result<(), Report> {
        self.analyze_pipelined(package, modules, None)
    }

    pub fn analyze_pipelined(
        &mut self,
        package: &mut PackageSymbolTable,
        modules: &mut [&mut AbstractSyntaxTree],
        publish: Option<&mut (dyn FnMut(&mut PackageSymbolTable) + Send)>,
    ) -> Result<(), Report> {
        let mut sources = Vec::with_capacity(modules.len());
        let mut globals = Vec::new();
        for ast in modules {
            if ast.config.is_poisoned() {
                continue;
            }
            let file = ast.config.file_id();
            let target = &self.plan.targets[file.target_index()];
            if ast.has_globals() {
                globals.push(file);
            }
            if self.mode == Mode::Index || matches!(target.input, TargetInput::Source { .. }) {
                sources.push(&mut **ast);
            } else if ast.has_globals() {
                ast.analysis_globals(package);
                if ast.config.is_poisoned() {
                    return Ok(());
                }
            }
        }
        if let Some(publish) = publish {
            AbstractSyntaxTree::analysis_pipelined(package, &mut sources, publish);
        } else if !sources.is_empty() {
            AbstractSyntaxTree::analysis_batch(package, &mut sources);
        } else if globals.is_empty() {
            return Ok(());
        }
        // The caller reports semantic errors from the source AST. Do not
        // resolve partially completed instance identities for a failed batch.
        if sources.iter().any(|ast| ast.config.is_poisoned()) {
            return Ok(());
        }
        self.check_bodies(package, &sources, globals)
    }

    // Instantiation can add bodies to an already analyzed dependency.
    // Collect only new identities and keep the original ELIR in its owner.
    fn check_bodies(
        &mut self,
        package: &mut PackageSymbolTable,
        sources: &[&mut AbstractSyntaxTree],
        globals: Vec<FileId>,
    ) -> Result<(), Report> {
        let fresh: Vec<_> = package
            .take_completed_instances()
            .into_iter()
            .filter(|node| self.instances.insert(*node))
            .map(|node| node.instance(package.file(node.file()).unwrap()).unwrap())
            .collect();
        let bodies: Vec<_> = globals
            .into_iter()
            .map(Body::Globals)
            .chain(fresh.iter().map(Body::Function))
            .chain(
                sources
                    .iter()
                    .flat_map(|ast| &ast.body)
                    .filter(|f| !elir::is_instance(package, f))
                    .map(Body::Function),
            )
            .collect();
        let path = |file: FileId| self.plan.targets[file.target_index()].file.as_path();
        let mut errors = Vec::new();
        // Declarations and source contracts are immutable for this batch. Keep
        // tracing and publication on the caller after all workers have joined.
        let check = |body: Body<'_>| match body {
            Body::Globals(file) => elir::check_globals(package, file, path(file))
                .err()
                .map(|report| (None, report)),
            Body::Function(f) => {
                let node = Callable::of(f);
                elir::check_function(f, package, path(node.file()))
                    .err()
                    .map(|report| (Some(node), report))
            }
        };
        let failures: Vec<_> = if mlc_instance::parallelism(bodies.len()) > 1 {
            bodies.par_iter().copied().filter_map(check).collect()
        } else {
            bodies.iter().copied().filter_map(check).collect()
        };
        let mut traces = None;
        for (node, mut report) in failures {
            if let Some(node) = node
                && self.instances.contains(&node)
            {
                let graph = traces.get_or_insert_with(|| {
                    trace::Calls::collect(&bodies, package, &self.instances, self.plan)
                });
                graph.annotate(node, &mut report);
            }
            errors.extend(report.diagnostics);
        }
        if errors.is_empty() {
            Ok(())
        } else {
            errors.sort_by_key(|d| {
                d.source
                    .as_ref()
                    .map(|s| (s.file.clone(), s.span.start, s.span.end, d.message.clone()))
            });
            Err(Report::new(errors))
        }
    }

    pub fn finish(mut self, package: &mut PackageSymbolTable) -> Result<HashSet<Callable>, Report> {
        // CTFE may request a concrete root after the last module.
        self.check_bodies(package, &[], Vec::new())?;
        Ok(self.instances)
    }
}
