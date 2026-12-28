//! Cache only portable products. Arena IDs are valid for one analysis session.
use super::{Generated, LlvmType};
use mlc_builder::{
    artifacts::{self, DependencyHash, Manifest, content_hash, semantic_hash},
    plan::{BuildPlan, Target, TargetInput},
};
use mlc_diagnostic::Diagnostic;
use mlc_semantic::ast::symbol_name::SymbolName;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

#[derive(Default, Serialize, Deserialize)]
struct Module {
    helpers: BTreeSet<String>,
    summary: artifacts::InterfaceSummary,
    input: String,
    interface: DependencyHash,
    expanded: String,
    ir: String,
    warnings: Vec<(String, usize, usize)>,
    ctfe_files: BTreeSet<usize>,
}

#[derive(Default, Serialize, Deserialize)]
struct Snapshot {
    ctfe: BTreeMap<usize, PathBuf>,
    files: Vec<Module>,
    entry: Option<(String, bool)>,
    supplement: Option<String>,
    instances: bool,
}

pub(super) struct Session {
    path: Option<PathBuf>,
    state: Snapshot,
    dirty: Vec<bool>,
    changed_interfaces: BTreeSet<usize>,
}

fn source_fingerprint(target: &Target) -> Result<String, String> {
    match &target.input {
        TargetInput::Source {
            text,
            module,
            generated,
            ..
        } => {
            let source = content_hash(text.as_bytes());
            if *generated == 0 {
                Ok(source)
            } else {
                semantic_hash(&(source, &module[module.len() - generated..]))
            }
        }
        TargetInput::Declaration(manifest) => {
            Ok(content_hash(&artifacts::to_binary(&manifest.manifest)?))
        }
        TargetInput::Builtin(_) => Ok(target.module_name.clone()),
    }
}

impl Session {
    pub fn dirty(&self) -> &[bool] {
        &self.dirty
    }

    /// Reuse signatures from the validated syntax cache. Keep template bodies
    /// for new instances and entire modules that can become dirty later.
    pub fn load_declarations(
        &self,
        plan: &BuildPlan,
        triplet: &str,
    ) -> Result<
        std::collections::HashMap<usize, mlc_syntax::parser::out::TempModule>,
        mlc_diagnostic::Report,
    > {
        use mlc_syntax::parser::out::{TempFunc, TempGlobalStmt as Item, TempInterface};
        let mut required = self.dirty.clone();
        for &id in &plan.order {
            let target = &plan.targets[id.0];
            required[id.0] = self.analyze(id.0)
                || target.requires.iter().any(|dep| required[dep.0])
                || matches!(&target.input, TargetInput::Source { module, .. }
                    if module.iter().any(|(item, _)| matches!(item, Item::Variable(_))));
        }
        mlc_builder::frontend::Pipeline::load_with(plan, triplet, |id, module| {
            if required[id.0] {
                return module.clone();
            }
            module
                .iter()
                .map(|(item, span)| {
                    let declaration = match item {
                        Item::Func(f) if f.symbol.generics.is_empty() && !f.symbol.constant => {
                            Item::Func(TempFunc {
                                symbol: f.symbol.clone(),
                                body: None,
                            })
                        }
                        Item::Interface(f)
                            if f.symbol.generics.is_empty() && f.symbol.owner_args.is_empty() =>
                        {
                            Item::Interface(TempInterface {
                                symbol: f.symbol.clone(),
                                body: None,
                            })
                        }
                        _ => item.clone(),
                    };
                    (declaration, *span)
                })
                .collect()
        })
    }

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
            changed_interfaces: BTreeSet::new(),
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
                    t.project_source,
                    matches!(&t.input, TargetInput::Declaration(a) if a.shared),
                    t.requires.iter().map(|id| id.0).collect::<Vec<_>>(),
                    t.reexports.iter().map(|id| id.0).collect::<Vec<_>>(),
                    t.supers.iter().map(|id| id.0).collect::<Vec<_>>(),
                )
            })
            .collect::<Vec<_>>();
        let key = semantic_hash(&(
            "project-macro-helpers-v5-macro-warnings",
            super::super::SEMANTIC_REVISION,
            mlc_ctfe::HOST_ABI,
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
        // Only the source component is independent. Fold dependency hashes
        // and surface serialization errors in the original topological order.
        let mut timing = mlc_builder::timing::Timer::new("fingerprints");
        let sources = super::ordered_map(&plan.order, |id| source_fingerprint(&plan.targets[id.0]));
        timing.mark("source");
        for (&id, source) in plan.order.iter().zip(sources) {
            let source = source?;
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
                        &target.usings,
                        deps,
                        Some(SymbolName::module_initializer(&target.module_name)),
                    )?;
                    m.dependency_hash()?
                }
                TargetInput::Declaration(m) => m.manifest.dependency_hash()?,
                TargetInput::Builtin(_) => DependencyHash::default(),
            };
        }
        timing.mark("dependencies");
        Ok(session)
    }

    pub fn summaries(&self) -> Vec<artifacts::InterfaceSummary> {
        self.state
            .files
            .iter()
            .map(|file| {
                // Helpers are visible to expanded calls within this compilation only.
                let mut summary = file.summary.clone();
                for name in &file.helpers {
                    summary.purity.remove(name);
                    summary.ctfe_eligibility.remove(name);
                }
                summary
            })
            .collect()
    }

    pub fn is_helper(&self, id: usize, name: &str) -> bool {
        self.state.files[id]
            .helpers
            .contains(name.rsplit("::").next().unwrap())
    }

    pub fn restore_summary(
        &self,
        package: &mut mlc_semantic::ast::symbols::PackageSymbolTable,
        id: usize,
    ) {
        self.state.files[id]
            .summary
            .install(package, mlc_semantic::ast::config::FileId::from_target(id));
    }

    pub fn record_summary(&mut self, id: usize, summary: artifacts::InterfaceSummary) {
        let file = &mut self.state.files[id];
        // Alias dependencies are already compared by source_interface. Keep the
        // complete table for publication without invalidating on private aliases.
        if file.summary.ctfe_eligibility != summary.ctfe_eligibility
            || file.summary.global_signatures != summary.global_signatures
            || file.summary.purity != summary.purity
        {
            self.changed_interfaces.insert(id);
        }
        file.summary = summary;
    }

    // Providers precede users. Body edits can change the resolved interface
    // even if all declared types remain identical.
    pub fn refresh_imports(&mut self, plan: &BuildPlan, id: usize) {
        if !self.dirty[id] && !self.changed_interfaces.is_empty() {
            self.dirty[id] = plan
                .visible_imports(plan.targets[id].id)
                .iter()
                .any(|dep| self.changed_interfaces.contains(&dep.0));
        }
    }

    pub fn complete(&mut self, plan: &BuildPlan) -> Option<Generated> {
        if self.state.ctfe.values().any(|p| {
            std::fs::read(p).map_or(true, |bytes| {
                artifacts::cache::verified_payload(&bytes).is_none()
            })
        }) {
            return None;
        }
        if self.dirty.iter().any(|&changed| changed) {
            return None;
        }
        let mut modules = vec![];
        let mut global_inits = vec![];
        for &id in &plan.order {
            let target = &plan.targets[id.0];
            if matches!(target.input, TargetInput::Source { .. }) {
                modules.push((id.0, std::mem::take(&mut self.state.files[id.0].ir)));
                global_inits.push((id.0, SymbolName::module_initializer(&target.module_name)));
            }
        }
        Some(Generated {
            ir_ready: mlc_builder::timing::Timer::new("build"),
            ctfe: self.state.ctfe.clone(),
            summaries: self.summaries(),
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
        self.state.files[id].helpers = module
            .iter()
            .filter_map(|(item, span)| match item {
                mlc_syntax::parser::out::TempGlobalStmt::Func(f)
                    if span.start == 0
                        && span.end == 0
                        && f.symbol.name.starts_with("__mlc_macro_") =>
                {
                    Some(f.symbol.name.clone())
                }
                _ => None,
            })
            .collect();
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

    pub fn reuse(&mut self, id: usize) -> Option<String> {
        if self.dirty[id] {
            return None;
        }
        let file = &mut self.state.files[id];
        Some(std::mem::take(&mut file.ir))
    }

    pub fn replay(&self, plan: &BuildPlan, id: usize) -> Result<(), mlc_diagnostic::Report> {
        let target = &plan.targets[id];
        let TargetInput::Source { text, .. } = &target.input else {
            return Ok(());
        };
        super::report_warnings(
            plan.strict_for(id),
            self.state.files[id]
                .warnings
                .iter()
                .map(|(message, start, end)| {
                    Diagnostic::warning(message.clone()).at(
                        target.file.to_string_lossy(),
                        std::sync::Arc::<str>::from(text.as_str()),
                        *start..*end,
                    )
                }),
        )
    }

    pub fn record(&mut self, id: usize, ast: &mlc_semantic::ast::AbstractSyntaxTree) {
        if self.path.is_none() {
            return;
        }
        let file = &mut self.state.files[id];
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
        publication: Option<&mlc_builder::publication::Batch>,
    ) -> Result<(), String> {
        let Some(path) = self.path else { return Ok(()) };
        self.state.entry = entry.map(|(name, ty)| (name, ty == LlvmType::Void));
        self.state.instances = instances;
        self.state.ctfe.clone_from(&generated.ctfe);
        for (caller, files) in dependencies {
            self.state.files[caller].ctfe_files.extend(files);
        }
        self.state.supplement.clone_from(&generated.supplement);
        for (id, ir) in &generated.modules {
            self.state.files[*id].ir.clone_from(ir);
        }
        let save = move || {
            let clock = mlc_builder::timing::Timer::new("frontend");
            let result = artifacts::cache::write(&path, &self.state);
            clock.elapsed("snapshot_write");
            result
        };
        publication
            .expect("snapshot path requires a publication batch")
            .submit(save)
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
        build_with_stages(root, expected, expected)
    }

    fn build_with_stages(root: &Path, analyzed: &[&str], lowered: &[&str]) -> Generated {
        let plan =
            BuildPlan::discover(&root.join("main.mml"), &ImportResolver { lib_dirs: vec![] })
                .unwrap();
        let plan = std::sync::Arc::new(plan);
        let publication = mlc_builder::publication::Batch::new().unwrap();
        let generated = generate_with_module_configs(
            &plan,
            mlc_manifest::Target::default().triplet(),
            TargetKind::Bin,
            Default::default(),
            &Default::default(),
            Some(root.join("build")),
            std::time::Duration::from_secs(3),
            Default::default(),
            false,
            Some((root, &publication)),
            None,
            false,
        )
        .unwrap()
        .unwrap();
        publication.finish().unwrap();
        for (counter, expected) in [(&ANALYZED, analyzed), (&LOWERED, lowered)] {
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
    fn macro_calls_leave_the_provider_object_and_interface_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("provider.mml"),
            "import std::meta; export macro func answer!()->i32 { return 42; }",
        )
        .unwrap();
        let main = root.join("main.mml");
        std::fs::write(&main, "import provider; func main()->i32 { return 0; }").unwrap();
        let before = build(root, &["provider", "main"]);
        std::fs::write(
            &main,
            "import provider; func main()->i32 { return provider::answer!(); }",
        )
        .unwrap();
        let after = build(root, &["provider", "main"]);
        let (id, provider) = &before.modules[0];
        assert_eq!(provider, &after.modules[0].1);
        assert_eq!(before.summaries[*id], after.summaries[*id]);
        assert!(after.supplement.as_ref().unwrap().contains("__mlc_macro_"));
        let cached = build(root, &[]);
        assert_eq!(after.supplement, cached.supplement);
        assert_eq!(after.summaries, cached.summaries);
    }

    #[test]
    fn private_alias_edits_stop_at_the_public_surface() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("main.mml"),
            "import data; func main() { data::read(1); }",
        )
        .unwrap();
        let check =
            |unused, used, expected: &[&str]| {
                std::fs::write(root.join("data.mml"), format!(
                "using Unused = {unused}; using Value = {used}; export func read(x:Value) {{}}"
            )).unwrap();
                let generated = build(root, expected);
                let table = generated
                    .summaries
                    .iter()
                    .find(|s| !s.using_table.is_empty())
                    .unwrap();
                assert_eq!(table.using_table["data::Unused"], unused);
                assert_eq!(table.using_table["data::Value"], used);
            };
        check("i32", "i32", &["data", "main"]);
        check("i64", "i32", &["data"]);
        check("i64", "i64", &["data", "main"]);
    }

    #[test]
    fn template_dependencies_follow_aliases_but_skip_shadowed_names() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("main.mml"),
            "import data; func main() { data::read(1); }",
        )
        .unwrap();
        let check = |shadow, used, lowered: &[&str]| {
            std::fs::write(
                root.join("data.mml"),
                format!(
                    "using T = {shadow}; using Inner = {used}; using Value = Inner;
                     export func<T> read(x:T) {{ val n:Value = 1; }}"
                ),
            )
            .unwrap();
            // A changed build collects instance requests from every body.
            // Stable template hashes still let the caller reuse its LLVM IR.
            let analyzed: &[&str] = if lowered.is_empty() {
                &[]
            } else {
                &["data", "main"]
            };
            build_with_stages(root, analyzed, lowered);
        };
        check("i32", "i32", &["data", "main"]);
        check("i64", "i32", &["data"]);
        check("i64", "i64", &["data", "main"]);
        check("i64", "i64", &[]);
    }

    #[test]
    fn global_interface_tracks_exported_constants_only() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let data = root.join("data.mml");
        std::fs::write(
            root.join("main.mml"),
            "import data; func main()->i32{return data::k;}",
        )
        .unwrap();
        let check = |value: &str, constant: &str, expected: &[&str]| {
            std::fs::write(
                &data,
                format!("global val x={value};export global const k={constant};"),
            )
            .unwrap();
            build(root, expected);
        };
        check("1", "1+2", &["data", "main"]);
        check("2", "3", &["data"]);
        check("2", "4", &["data", "main"]);
        check("true", "4", &["data"]);
    }

    #[test]
    fn changed_purity_propagates_through_reexports_and_cached_callers() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("main.mml"),
            "import mid;func main()->i32{return mid::f();}",
        )
        .unwrap();
        std::fs::write(
            root.join("mid.mml"),
            "import dep;export func f()->i32{return dep::get();}",
        )
        .unwrap();
        let edit = |value: &str| {
            std::fs::write(
                root.join("dep.mml"),
                format!("global val x=1;export func get()->i32{{return {value};}}"),
            )
            .unwrap()
        };
        edit("1");
        build(root, &["dep", "mid", "main"]);
        edit("x");
        build(root, &["dep", "mid", "main"]);
        edit("x+1");
        build(root, &["dep"]);
    }

    #[test]
    fn clean_provider_keeps_templates_for_first_instance_after_edit() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("provider.mml"),
            "export func<T> id(x:T)->T { return x; } export func value()->i32 { return 42; }",
        )
        .unwrap();
        let entry = root.join("main.mml");
        std::fs::write(
            &entry,
            "import provider; func main()->i32 { return provider::value(); }",
        )
        .unwrap();
        let first = build(root, &["provider", "main"]);
        std::fs::write(
            &entry,
            "import provider; func main()->i32 { return provider::id(provider::value()); }",
        )
        .unwrap();
        let edited = build(root, &["main"]);
        assert_eq!(first.modules[0], edited.modules[0]);
        assert!(edited.supplement.unwrap().contains("provider::id<i32>"));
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
    fn cached_entry_keeps_its_optimized_instances_after_dependency_edit() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("main.mml"),
            "import dep; func<T> id(x:T)->T{return x;} func main()->i32{return id(dep::get());}",
        )
        .unwrap();
        let compile = |value| {
            std::fs::write(
                root.join("dep.mml"),
                format!("export func get()->i32{{return {value};}}"),
            )
            .unwrap();
            let plan =
                BuildPlan::discover(&root.join("main.mml"), &ImportResolver { lib_dirs: vec![] })
                    .unwrap();
            let plan = std::sync::Arc::new(plan);
            let publication = mlc_builder::publication::Batch::new().unwrap();
            let result = generate_with_module_configs(
                &plan,
                mlc_manifest::Target::default().triplet(),
                TargetKind::Bin,
                mlc_codegen::CodegenConfig {
                    optimized: true,
                    debug_info: false,
                },
                &Default::default(),
                Some(root.join("build")),
                std::time::Duration::from_secs(3),
                Default::default(),
                false,
                Some((root, &publication)),
                None,
                false,
            )
            .unwrap()
            .unwrap();
            publication.finish().unwrap();
            ANALYZED.take();
            let lowered = LOWERED.take();
            assert_eq!(lowered.contains(&plan.entry.0), value == 1);
            assert!(
                result
                    .supplement
                    .unwrap()
                    .lines()
                    .any(|line| line.starts_with("define ") && line.contains("main::id<i32>"))
            );
        };
        compile(1);
        compile(2);
    }

    #[test]
    fn sibling_modules_share_one_instance_definition() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("dep.mml"), "export func<T> id(x:T)->T{return x;}").unwrap();
        for name in ["left", "right"] {
            std::fs::write(
                root.join(format!("{name}.mml")),
                "import dep; export func get()->i32{return dep::id<i32>(7);}",
            )
            .unwrap();
        }
        std::fs::write(
            root.join("main.mml"),
            "import left; import right; func main()->i32{return left::get()+right::get();}",
        )
        .unwrap();
        let ir = build(root, &["dep", "left", "right", "main"])
            .supplement
            .unwrap();
        assert_eq!(
            ir.lines()
                .filter(|line| line.starts_with("define ") && line.contains("dep::id<i32>"))
                .count(),
            1
        );
    }

    #[test]
    fn adding_and_removing_an_instance_updates_the_supplement() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let entry = root.join("main.mml");
        let plain = "func main() -> i32 { return 0; }";
        std::fs::write(&entry, plain).unwrap();
        let original = build(root, &["main"]);
        std::fs::write(
            &entry,
            "func<ty> id(a:ty) -> ty { return a; } func main() -> i32 { return id<i32>(1); }",
        )
        .unwrap();
        let new = build(root, &["main"]);
        assert!(new.supplement.as_ref().unwrap().contains("main::id<i32>"));
        assert_eq!(new.supplement, build(root, &[]).supplement);
        std::fs::write(&entry, plain).unwrap();
        assert_eq!(original.supplement, build(root, &["main"]).supplement);
    }
}
