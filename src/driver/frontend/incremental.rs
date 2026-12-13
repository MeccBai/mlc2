//! Cache only portable products. Arena IDs are valid for one analysis session.
use super::{Generated, LlvmType};
use mlc_builder::{
    artifacts::{self, DependencyHash, Manifest, content_hash, semantic_hash},
    plan::{BuildPlan, TargetInput},
};
use mlc_core::ast::symbol_name::SymbolName;
use mlc_diagnostic::Diagnostic;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

#[derive(Default, Serialize, Deserialize)]
struct Module {
    return_sources: artifacts::ReturnSources,
    input: String,
    interface: DependencyHash,
    expanded: String,
    ir: String,
    warnings: Vec<(String, usize, usize)>,
    local_instances: bool,
    ctfe_files: BTreeSet<usize>,
}

#[derive(Default, Serialize, Deserialize)]
struct Snapshot {
    files: Vec<Module>,
    entry: Option<(String, bool)>,
    supplement: Option<String>,
    instances: bool,
}

pub(super) struct Session {
    path: Option<PathBuf>,
    state: Snapshot,
    dirty: Vec<bool>,
    changed_sources: BTreeSet<usize>,
}

impl Session {
    pub fn open(
        plan: &BuildPlan,
        root: Option<&Path>,
        options: impl Serialize,
    ) -> Result<Self, String> {
        let mut session = Self {
            path: None,
            state: Snapshot {
                files: (0..plan.targets.len()).map(|_| Module::default()).collect(),
                ..Default::default()
            },
            changed_sources: BTreeSet::new(),
            dirty: vec![true; plan.targets.len()],
        };
        let Some(root) = root else { return Ok(session) };
        // Ordinals may be used only within this exact resolved graph.
        let graph = plan
            .targets
            .iter()
            .map(|t| {
                (
                    &t.file,
                    &t.module_name,
                    t.requires.iter().map(|id| id.0).collect::<Vec<_>>(),
                    t.reexports.iter().map(|id| id.0).collect::<Vec<_>>(),
                    t.supers.iter().map(|id| id.0).collect::<Vec<_>>(),
                )
            })
            .collect::<Vec<_>>();
        let key = semantic_hash(&(
            "ctfe-files",
            artifacts::FORMAT_VERSION,
            options,
            plan.entry.0,
            graph,
        ))?;
        let path = root.join(".frontend").join(key);
        session.state = artifacts::cache::read(&path)?.unwrap_or_else(|| Snapshot {
            files: (0..plan.targets.len()).map(|_| Module::default()).collect(),
            ..Default::default()
        });
        session.path = Some(path);
        for &id in &plan.order {
            let target = &plan.targets[id.0];
            let deps = target
                .requires
                .iter()
                .filter_map(|dep| {
                    let dependency = &plan.targets[dep.0];
                    (!matches!(dependency.input, TargetInput::Builtin(_))).then(|| {
                        (
                            dependency.module_name.clone(),
                            session.state.files[dep.0].interface.clone(),
                        )
                    })
                })
                .collect::<BTreeMap<_, _>>();
            let file = &mut session.state.files[id.0];
            let source = match &target.input {
                TargetInput::Source { text, .. } => content_hash(text.as_bytes()),
                TargetInput::Declaration(manifest) => {
                    content_hash(&artifacts::to_binary(manifest)?)
                }
                TargetInput::Builtin(_) => target.module_name.clone(),
            };
            let input = semantic_hash(&(source, &deps))?;
            session.dirty[id.0] = file.input != input;
            if !session.dirty[id.0] {
                continue;
            }
            file.input = input;
            file.interface = match &target.input {
                TargetInput::Source { module, .. } => {
                    let m = Manifest::source_interface(
                        module,
                        deps,
                        Some(SymbolName::module_initializer(&target.module_name)),
                    )?;
                    m.dependency_hash()?
                }
                TargetInput::Declaration(m) => m.dependency_hash()?,
                TargetInput::Builtin(_) => DependencyHash::default(),
            };
        }
        Ok(session)
    }

    pub fn sources(&self) -> Vec<artifacts::ReturnSources> {
        self.state
            .files
            .iter()
            .map(|f| f.return_sources.clone())
            .collect()
    }

    pub fn restore_sources(
        &self,
        package: &mut mlc_core::ast::symbols::PackageSymbolTable,
        id: usize,
    ) {
        mlc_builder::eir_sources::install(
            package,
            mlc_core::ast::config::FileId::new(id),
            &self.state.files[id].return_sources,
        )
    }

    pub fn record_sources(&mut self, id: usize, sources: artifacts::ReturnSources) {
        if self.state.files[id].return_sources != sources {
            self.state.files[id].return_sources = sources;
            self.changed_sources.insert(id);
        }
    }

    // Providers are visited before users. A body edit can change a borrow
    // contract even if every parameter and the result type stayed identical.
    pub fn refresh_imports(&mut self, plan: &BuildPlan, id: usize) {
        if !self.dirty[id] && !self.changed_sources.is_empty() {
            self.dirty[id] = plan
                .visible_imports(plan.targets[id].id)
                .iter()
                .any(|dep| self.changed_sources.contains(&dep.0));
        }
    }

    pub fn complete(&mut self, plan: &BuildPlan) -> Option<Generated> {
        if self.dirty.iter().any(|&changed| changed) {
            return None;
        }
        let mut modules = vec![];
        let mut global_inits = vec![];
        for &id in &plan.order {
            self.replay(plan, id.0);
            let target = &plan.targets[id.0];
            if matches!(target.input, TargetInput::Source { .. }) {
                modules.push((id.0, std::mem::take(&mut self.state.files[id.0].ir)));
                global_inits.push((id.0, SymbolName::module_initializer(&target.module_name)));
            }
        }
        Some(Generated {
            return_sources: self.sources(),
            modules,
            global_inits,
            supplement: self.state.supplement.take(),
            entry_return: self.entry().map(|(name, ty)| {
                if name == "main" {
                    ty
                } else {
                    LlvmType::Int(32)
                }
            }),
        })
    }

    pub fn entry(&self) -> Option<(String, LlvmType)> {
        self.state.entry.as_ref().map(|(name, void)| {
            (
                name.clone(),
                if *void {
                    LlvmType::Void
                } else {
                    LlvmType::Int(32)
                },
            )
        })
    }

    pub fn expanded(
        &mut self,
        id: usize,
        module: &mlc_syntax::parser::out::TempModule,
    ) -> Result<(), String> {
        if self.path.is_none() {
            return Ok(());
        }
        // A macro in another module can inject helpers into an unchanged module.
        let hash = content_hash(&artifacts::to_binary(module)?);
        let file = &mut self.state.files[id];
        self.dirty[id] |= file.expanded != hash;
        file.expanded = hash;
        Ok(())
    }

    // Called after all macro expansions. Each set already contains the entire closure.
    pub fn invalidate_ctfe(&mut self) {
        let changed = self.dirty.clone();
        for (id, module) in self.state.files.iter().enumerate() {
            self.dirty[id] |= module.ctfe_files.iter().any(|&dep| changed[dep]);
        }
    }

    pub fn analyze(&self, id: usize) -> bool {
        // Instance requests are collected by body analysis for the whole package.
        self.dirty[id] || self.state.instances
    }

    pub fn reuse(&mut self, id: usize, local: bool) -> Option<String> {
        if self.dirty[id] {
            return None;
        }
        let file = &mut self.state.files[id];
        if local || file.local_instances {
            return None;
        }
        Some(std::mem::take(&mut file.ir))
    }

    pub fn replay(&self, plan: &BuildPlan, id: usize) {
        let target = &plan.targets[id];
        let TargetInput::Source { text, .. } = &target.input else {
            return;
        };
        for (message, start, end) in &self.state.files[id].warnings {
            crate::output::diagnostic(Diagnostic::warning(message.clone()).at(
                target.file.to_string_lossy(),
                std::sync::Arc::<str>::from(text.as_str()),
                *start..*end,
            ));
        }
    }

    pub fn record(&mut self, id: usize, ast: &mlc_core::ast::AbstractSyntaxTree, local: bool) {
        if self.path.is_none() {
            return;
        }
        let file = &mut self.state.files[id];
        file.local_instances = local;
        file.ctfe_files.clear();
        file.warnings = ast
            .config
            .warning_handle()
            .warnings
            .iter()
            .map(|w| (w.warning.to_string(), w.span.start, w.span.end))
            .collect();
    }

    pub fn save(
        mut self,
        generated: &Generated,
        entry: Option<(String, LlvmType)>,
        instances: bool,
        dependencies: BTreeMap<usize, BTreeSet<usize>>,
    ) -> Result<(), String> {
        let Some(path) = self.path else { return Ok(()) };
        self.state.entry = entry.map(|(name, ty)| (name, ty == LlvmType::Void));
        self.state.instances = instances;
        for (caller, files) in dependencies {
            self.state.files[caller].ctfe_files.extend(files);
        }
        self.state.supplement.clone_from(&generated.supplement);
        for (id, ir) in &generated.modules {
            self.state.files[*id].ir.clone_from(ir);
        }
        artifacts::cache::write(&path, &self.state)
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static ANALYZED: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(vec![]) };
    pub(super) static LOWERED: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(vec![]) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::frontend::generate_with_module_configs;
    use mlc_builder::{plan::ImportResolver, project::TargetKind};

    fn build(root: &Path, expected: &[&str]) -> Generated {
        let plan =
            BuildPlan::discover(&root.join("main.mml"), &ImportResolver { lib_dirs: vec![] })
                .unwrap();
        let generated = generate_with_module_configs(
            &plan,
            mlc_manifest::Target::default().triplet(),
            TargetKind::Bin,
            Default::default(),
            false,
            &Default::default(),
            Some(root.join("build")),
            std::time::Duration::from_secs(3),
            Default::default(),
            false,
            Some(root),
            None,
        )
        .unwrap();
        for counter in [&ANALYZED, &LOWERED] {
            let actual = counter
                .take()
                .into_iter()
                .map(|i| plan.targets[i].module_name.as_str())
                .collect::<Vec<_>>();
            assert_eq!(actual, expected);
        }
        generated
    }

    #[test]
    fn warm_build_skips_frontend_and_edits_stop_at_stable_interfaces() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("main.mml"),
            "import middle; func main() -> i32 { return middle::f(); }",
        )
        .unwrap();
        std::fs::write(
            root.join("middle.mml"),
            "import leaf; export func f() -> i32 { return leaf::f(); }",
        )
        .unwrap();
        let leaf = root.join("leaf.mml");
        std::fs::write(&leaf, "export func f() -> i32 { return 1; }").unwrap();
        let first = build(root, &["leaf", "middle", "main"]);
        let hit = build(root, &[]);
        assert_eq!(first.modules, hit.modules);
        assert_eq!(first.supplement, hit.supplement);
        std::fs::write(&leaf, "export func f() -> i32 { return 2; }").unwrap();
        let edited = build(root, &["leaf"]);
        assert_ne!(first.modules[0], edited.modules[0]);
        assert_eq!(first.modules[1..], edited.modules[1..]);
        assert_eq!(first.supplement, edited.supplement);
        std::fs::write(
            &leaf,
            "export func f() -> i32 { return 2; } export func g() {}",
        )
        .unwrap();
        build(root, &["leaf", "middle"]);
        build(root, &[]);
    }

    #[test]
    fn adding_and_removing_an_instance_updates_the_supplement() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let entry = root.join("main.mml");
        let plain = "func main() -> i32 { return 0; }";
        std::fs::write(&entry, plain).unwrap();
        let original = build(root, &["main"]);
        std::fs::write(&entry, "generic T {}; func<ty:T> id(a:ty) -> ty { return a; } func main() -> i32 { return id<i32>(1); }").unwrap();
        let new = build(root, &["main"]);
        assert!(new.supplement.as_ref().unwrap().contains("main::id<i32>"));
        assert_eq!(new.supplement, build(root, &[]).supplement);
        std::fs::write(&entry, plain).unwrap();
        assert_eq!(original.supplement, build(root, &["main"]).supplement);
    }
}
