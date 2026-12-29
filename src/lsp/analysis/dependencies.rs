//! Editor-only, dependency-first indexing. The saved entry never enters the
//! published view, so every completion probe can replace its declarations.
use super::completion::Catalog;
use super::*;
use mlc_builder::{
    frontend::{Mode, Pipeline},
    plan::{TargetIndex, parse_editor_module},
};
use mlc_semantic::ast::config::TargetLayout;
use std::sync::LazyLock;

static DISCOVERY: LazyLock<rayon::ThreadPool> = LazyLock::new(|| {
    rayon::ThreadPoolBuilder::new()
        .thread_name(|i| format!("mlc-index-{i}"))
        .build()
        .expect("LSP discovery pool")
});

pub(super) fn discover(
    entry: &Path,
    paths: &PathResolver,
    editor: Option<&HashMap<PathBuf, &str>>,
) -> Result<BuildPlan, Report> {
    DISCOVERY.install(|| match editor {
        Some(sources) => BuildPlan::discover_editor(entry, paths, sources),
        None => BuildPlan::discover_with_paths(entry, paths),
    })
}

// BuildPlan.order is topological. Keep its order inside a wave so symbol
// publication and diagnostics are deterministic.
pub(super) fn layers(plan: &BuildPlan) -> Vec<Vec<TargetIndex>> {
    let mut levels = vec![0; plan.targets.len()];
    let mut waves: Vec<Vec<TargetIndex>> = Vec::new();
    for &id in &plan.order {
        let level = plan.targets[id.0]
            .requires
            .iter()
            .map(|dep| levels[dep.0] + 1)
            .max()
            .unwrap_or(0);
        levels[id.0] = level;
        if level == waves.len() {
            waves.push(Vec::new());
        }
        waves[level].push(id);
    }
    waves
}

pub(super) struct Cache {
    pub plan: BuildPlan,
    pub package: PackageSymbolTable,
    pub layout: TargetLayout,
    pub triplet: String,
    pub release: bool,
    // Raw source modules already live in the plan. Preserve only the
    // exceptions for which expansion changed the semantic input.
    pub changed_modules: HashMap<usize, TempModule>,
}

fn bindings(module: &TempModule) -> impl Iterator<Item = &TempGlobalStmt> {
    module.iter().filter_map(|(stmt, _)| {
        matches!(stmt, TempGlobalStmt::Import(_) | TempGlobalStmt::Using(_)).then_some(stmt)
    })
}

impl Cache {
    /// None requests full discovery. Empty candidates after an analyzed
    /// expression are a valid result and must not repeat that work.
    pub(super) fn probe(&self, text: &str) -> Option<Catalog> {
        let _recovery = mlc_diagnostic::ice::recoverable();
        let mut timer = mlc_builder::timing::Timer::new("lsp.reuse");
        let plan = &self.plan;
        let id = plan.entry;
        let target = &plan.targets[id.0];
        let TargetInput::Source { module: old, .. } = &target.input else {
            return None;
        };
        let module = parse_editor_module(&target.file, text, &self.triplet).ok()?;
        if !bindings(old).eq(bindings(&module))
            || module.iter().any(|(s, _)| {
                matches!(
                    s,
                    TempGlobalStmt::Inject(_)
                        | TempGlobalStmt::Driver(_)
                        | TempGlobalStmt::DriverAttribute(_)
                )
            })
        {
            return None;
        }
        timer.mark("parse");
        let lines = lexer::LineTable::new(text);
        let mut modules = Pipeline::load(plan, &self.triplet).ok()?;
        modules.insert(id.0, module);
        let mut context = plan.macro_context();
        context.targets[id.0].input = mlc_macros::TargetInput::Source {
            text,
            lines: &lines,
        };
        mlc_macros::expand_indexed(&context, &mut modules, true).ok()?;
        // A macro can inject helpers into a provider. Only reuse the frozen
        // tables if those declarations and their bodies remain identical.
        for (&dep, expanded) in &modules {
            if dep == id.0 {
                continue;
            }
            let expected =
                self.changed_modules
                    .get(&dep)
                    .or_else(|| match &plan.targets[dep].input {
                        TargetInput::Source { module, .. } => Some(module),
                        _ => None,
                    })?;
            if expanded != expected {
                return None;
            }
        }
        timer.mark("expand");
        let mut catalog = Catalog::new(plan, &modules);
        let mut package = self.package.worker_view();
        let mut pipeline = Pipeline::new(plan, self.layout, Mode::Index);
        let index = SemanticIndex::default();
        timer.mark("fork");
        let mut ast = pipeline.export(
            &mut package,
            id,
            modules.remove(&id.0).unwrap(),
            target.file.to_string_lossy().into_owned(),
            self.release,
            |config| {
                config.set_source_lines(lines);
                config.set_semantic_index(Some(index.clone()));
            },
        );
        if !ast.config.is_poisoned() {
            // A deliberately incomplete member is expected to report an error.
            // Its receiver is recorded before member lookup.
            let _diagnostics = pipeline.analyze(&mut package, &mut ast);
        }
        catalog.receivers = index.receivers();
        timer.mark("entry");
        Some(catalog)
    }
}
