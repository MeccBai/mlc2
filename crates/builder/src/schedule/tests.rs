mod executor;
use super::*;
use crate::{
    artifacts,
    plan::{ImportResolver, TargetInput},
};
use std::{
    fs,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

struct Project {
    root: tempfile::TempDir,
}
impl Project {
    fn new() -> Self {
        Self {
            root: tempfile::tempdir().unwrap(),
        }
    }
    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.root.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }
    fn plan(&self) -> BuildPlan {
        BuildPlan::discover(
            &self.root.path().join("main.mml"),
            &ImportResolver {
                lib_dirs: vec![self.root.path().join("lib")],
            },
        )
        .unwrap()
    }
    fn options(&self) -> BuildOptions {
        BuildOptions {
            mode: Default::default(),
            module_options: Default::default(),
            output: self.root.path().join("out"),
            target: mlc_manifest::Target::default().triplet().into(),
            compiler_id: "test-compiler-1".into(),
            compiler_options: vec![],
            module_fingerprints: Default::default(),
            workers: 2,
        }
    }
    fn build(&self, calls: Arc<AtomicUsize>) -> BuildReport {
        build(self.plan(), self.options(), move |_| {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(CompileOutput {
                summary: Default::default(),
                ir: None,
                global_init: None,
            })
        })
        .unwrap()
    }
}
fn count() -> Arc<AtomicUsize> {
    Arc::new(AtomicUsize::new(0))
}
fn built(report: &BuildReport) -> usize {
    report
        .results
        .iter()
        .filter(|r| matches!(r, NodeResult::Built(_)))
        .count()
}

#[test]
fn host_sidecar_tracks_content_and_repairs_cache_hits() {
    let project = Project::new();
    project.write("main.mml", "func main() {}");
    let host = project.write("host.bin", "first");
    let mut plan = project.plan();
    plan.targets[0].ctfe = Some(host.clone());
    let compile = || {
        let report = build(plan.clone(), project.options(), |_| {
            Ok(CompileOutput {
                summary: Default::default(),
                ir: None,
                global_init: None,
            })
        })
        .unwrap();
        assert!(report.succeeded(), "{report:?}");
        let artifact = report.results[0].artifact().unwrap();
        let path = artifact.path.with_extension(mlc_manifest::CTFE_EXTENSION);
        let bytes = fs::read(&path).unwrap();
        assert_eq!(bytes, fs::read(&host).unwrap());
        assert_eq!(
            artifact.manifest.config.ctfe_hash,
            Some(artifacts::content_hash(&bytes))
        );
        (built(&report), path)
    };
    let (n, path) = compile();
    assert_eq!(n, 1);
    fs::remove_file(&path).unwrap();
    assert_eq!(compile().0, 0);
    fs::write(path, "damaged").unwrap();
    assert_eq!(compile().0, 0);
    fs::write(&host, "second").unwrap();
    assert_eq!(compile().0, 0);
    plan.targets[0].ctfe = None;
    let report = build(plan, project.options(), |_| {
        panic!("unexpected OBJ rebuild")
    })
    .unwrap();
    let artifact = report.results[0].artifact().unwrap();
    let mut options = project.options();
    options
        .compiler_options
        .push("different-target-options".into());
    let rebuilt = build(project.plan(), options, |_| {
        Ok(CompileOutput {
            summary: Default::default(),
            ir: None,
            global_init: None,
        })
    })
    .unwrap();
    assert_eq!(built(&rebuilt), 1);
    assert_eq!(
        artifacts::load(&artifact.path)
            .unwrap()
            .manifest
            .config
            .ctfe_hash,
        Some(artifacts::content_hash(b"second"))
    );
}

#[test]
fn unchanged_build_reuses_all_artifacts() {
    let project = Project::new();
    project.write("main.mml", "import leaf; func main() {}");
    project.write("leaf.mml", "export func f() -> i32 { return 1; }");
    let calls = count();
    assert_eq!(built(&project.build(calls.clone())), 2);
    let cached = project.build(calls.clone());
    assert!(cached.succeeded());
    assert_eq!(built(&cached), 0);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[test]
fn documentation_is_published_recovered_and_removed_independently() {
    let project = Project::new();
    let source = r#"doc {
        summary: "One", param @1: "Input", returns: "Result",
        since: "1", deprecated: "old", replacement: "g", unstable: "preview", safety: "guard"
    } export func f(x:i32)->i32{return x;}"#;
    project.write("main.mml", source);
    let calls = count();
    let initial = project.build(calls.clone());
    let symbol = initial.results[0].artifact().unwrap();
    let path = symbol.path.with_extension(mlc_manifest::DOC_EXTENSION);
    let docs: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(docs["declarations"][0]["name"], "f");
    assert_eq!(docs["declarations"][0]["entries"][1]["index"], 1);
    assert_eq!(docs["declarations"][0]["entries"][1]["text"], "Input");
    let entries = docs["declarations"][0]["entries"].as_array().unwrap();
    for key in ["since", "deprecated", "replacement", "unstable", "safety"] {
        assert!(entries.iter().any(|entry| entry["key"] == key));
    }
    fs::remove_file(&path).unwrap();
    assert_eq!(built(&project.build(calls.clone())), 0);
    assert!(path.exists());
    project.write("main.mml", "export func f(x:i32)->i32{return x;}");
    assert!(project.build(calls).succeeded());
    assert!(!path.exists());
}

#[test]
fn progress_observes_each_cached_node_once() {
    let project = Project::new();
    project.write("main.mml", "import leaf; func main() {}");
    project.write("leaf.mml", "export func leaf() {}");
    project.build(count());
    let completed = count();
    let observer = completed.clone();
    let report = build_with_progress(
        project.plan(),
        project.options(),
        |_| Err("must hit cache".into()),
        move |_, result| {
            assert!(matches!(result, NodeResult::Cached(_)));
            observer.fetch_add(1, Ordering::SeqCst);
        },
    )
    .unwrap();
    assert!(report.succeeded());
    assert_eq!(completed.load(Ordering::SeqCst), 2);
}

#[test]
fn ordinary_body_change_does_not_rebuild_parent() {
    let project = Project::new();
    project.write("main.mml", "import leaf; func main() {}");
    project.write("leaf.mml", "export func f() -> i32 { return 1; }");
    project.build(count());
    project.write("leaf.mml", "export func f() -> i32 { return 2; }");
    let report = project.build(count());
    assert!(report.succeeded());
    assert_eq!(built(&report), 1);
    assert!(matches!(
        report.results[report
            .results
            .iter()
            .position(|r| r.artifact().unwrap().manifest.config.module_name == "main")
            .unwrap()],
        NodeResult::Cached(_)
    ));
}

#[test]
fn per_module_fingerprints_do_not_invalidate_unrelated_nodes() {
    let project = Project::new();
    project.write("main.mml", "import leaf; import other; func main() {}");
    project.write("leaf.mml", "export func f() {}");
    project.write("other.mml", "export func g() {}");
    let mut options = project.options();
    for name in ["main", "leaf", "other"] {
        options
            .module_fingerprints
            .insert(name.into(), "old-ir".into());
    }
    let compile = |_: CompileRequest<'_>| {
        Ok(CompileOutput {
            summary: Default::default(),
            ir: None,
            global_init: None,
        })
    };
    assert_eq!(
        built(&build(project.plan(), options.clone(), compile).unwrap()),
        3
    );
    options
        .module_fingerprints
        .insert("leaf".into(), "changed-ir".into());
    let report = build(project.plan(), options, compile).unwrap();
    assert_eq!(built(&report), 1);
    assert!(
        report
            .results
            .iter()
            .filter(|result| matches!(result, NodeResult::Built(_)))
            .all(|result| result.artifact().unwrap().manifest.config.module_name == "leaf")
    );
}

#[test]
fn implementation_change_stops_at_a_stable_dependency_hash_in_a_chain() {
    let project = Project::new();
    project.write("main.mml", "import middle; import other; func main() {}");
    project.write("middle.mml", "import leaf; export func middle() {}");
    project.write("leaf.mml", "export func f() -> i32 { return 1; }");
    project.write("other.mml", "export func other() {}");
    project.build(count());
    project.write("leaf.mml", "export func f() -> i32 { return 2; }");
    let report = project.build(count());
    assert!(report.succeeded());
    assert_eq!(built(&report), 1);
}

#[test]
fn signature_and_generic_body_changes_invalidate_direct_users() {
    for (before, after) in [
        (
            "export func f() -> i32 { return 1; }",
            "export func f() -> i64 { return 1; }",
        ),
        (
            "func<T> f(x:T) -> T { return x; }",
            "func<T> f(x:T) -> T { var y = x; return y; }",
        ),
    ] {
        let project = Project::new();
        project.write("main.mml", "import leaf; func main() {}");
        project.write("leaf.mml", before);
        project.build(count());
        project.write("leaf.mml", after);
        let report = project.build(count());
        assert!(report.succeeded(), "{report:?}");
        assert_eq!(built(&report), 2);
    }
}

#[test]
fn compiler_options_invalidate_cache() {
    let project = Project::new();
    project.write("main.mml", "func main() {}");
    project.build(count());
    let mut options = project.options();
    options.compiler_options.push("optimize".into());
    let report = build(project.plan(), options, |_| {
        Ok(CompileOutput {
            summary: Default::default(),
            ir: None,
            global_init: None,
        })
    })
    .unwrap();
    assert_eq!(built(&report), 1);
}

#[test]
fn signature_change_stops_at_an_unchanged_middle_interface() {
    let project = Project::new();
    project.write("main.mml", "import middle; func main() {}");
    project.write("middle.mml", "import leaf; export func middle() {}");
    project.write("leaf.mml", "export func f() -> i32 { return 1; }");
    assert!(project.build(count()).succeeded());
    project.write("leaf.mml", "export func f() -> i64 { return 1; }");
    let report = project.build(count());
    assert!(report.succeeded());
    assert_eq!(built(&report), 2);
}

#[test]
fn changing_a_reexport_propagates_through_the_forwarder() {
    let project = Project::new();
    project.write("main.mml", "import middle; func main() {}");
    project.write("middle.mml", "export import leaf;");
    project.write("leaf.mml", "export func f() -> i32 { return 1; }");
    assert!(project.build(count()).succeeded());
    project.write("leaf.mml", "export func f() -> i64 { return 1; }");
    let report = project.build(count());
    assert!(report.succeeded());
    assert_eq!(built(&report), 3);
}

#[test]
fn imported_layout_changes_reach_transitive_users() {
    let project = Project::new();
    project.write("main.mml", "import middle; func main() {}");
    project.write(
        "middle.mml",
        "import leaf; export unit Wrapper { pub item:leaf::Item; }",
    );
    project.write("leaf.mml", "export unit Item { pub x:i32; }");
    assert!(project.build(count()).succeeded());
    project.write("leaf.mml", "export unit Item { pub x:i64; }");
    let report = project.build(count());
    assert!(report.succeeded());
    assert_eq!(built(&report), 3);
}

#[test]
fn result_failure_blocks_dependants_but_not_independent_tasks() {
    let project = Project::new();
    project.write("main.mml", "import bad; import good; func main() {}");
    project.write("bad.mml", "func bad() {}");
    project.write("good.mml", "func good() {}");
    let report = build(project.plan(), project.options(), |request| {
        if request.target.module_name == "bad" {
            Err("intentional semantic failure".into())
        } else {
            Ok(CompileOutput {
                summary: Default::default(),
                ir: None,
                global_init: None,
            })
        }
    })
    .unwrap();
    assert!(!report.succeeded());
    assert_eq!(
        report
            .results
            .iter()
            .filter(|r| matches!(r, NodeResult::Failed { .. }))
            .count(),
        1
    );
    assert_eq!(
        report
            .results
            .iter()
            .filter(|r| matches!(r, NodeResult::Blocked { .. }))
            .count(),
        1
    );
    assert_eq!(built(&report), 1);
}

#[test]
fn llvm_emits_object_cache_detects_corruption_and_link_key_tracks_body() {
    let project = Project::new();
    project.write("main.mml", "func main() -> i32 { return 1; }");
    let compile = |request: CompileRequest<'_>| {
        let TargetInput::Source { text, .. } = &request.target.input else {
            panic!("unexpected declaration")
        };
        let value = if text.contains("return 2") { 2 } else { 1 };
        Ok(CompileOutput {
            summary: Default::default(),
            global_init: None,
            ir: Some(format!("define i32 @main() {{ ret i32 {value} }}")),
        })
    };
    let first = build(project.plan(), project.options(), compile).unwrap();
    assert!(first.succeeded(), "{first:?}");
    assert_eq!(first.objects.len(), 1);
    fs::write(&first.objects[0], "corrupt").unwrap();
    assert!(artifacts::load(&first.results[0].artifact().unwrap().path).is_err());
    let repaired = build(project.plan(), project.options(), compile).unwrap();
    assert_eq!(built(&repaired), 1);
    assert_eq!(first.link_key, repaired.link_key);
    project.write("main.mml", "func main() -> i32 { return 2; }");
    let changed = build(project.plan(), project.options(), compile).unwrap();
    assert!(changed.succeeded());
    assert_ne!(first.link_key, changed.link_key);
}

#[test]
fn serialized_templates_keep_private_body_and_prebuilt_needs_no_callback() {
    let project = Project::new();
    project.write("main.mml", "func<T> f(x:T) -> T { return x; }");
    let report = project.build(count());
    assert!(report.succeeded(), "{report:?}");
    let artifact = report.results[0].artifact().unwrap();
    assert!(artifact.templates.is_some());
    assert!(artifact.manifest.symbols.functions.is_empty());
    assert_eq!(artifact.manifest.symbols.inner.len(), 1);
    let plan = BuildPlan::discover(&artifact.path, &ImportResolver { lib_dirs: vec![] }).unwrap();
    let report = build(plan, project.options(), |_| {
        Err("must not compile declarations".into())
    })
    .unwrap();
    assert!(report.succeeded(), "{report:?}");
    assert!(matches!(report.results[0], NodeResult::Declaration(_)));
    let generic = artifact.path.with_extension("mg");
    fs::write(generic, "tampered").unwrap();
    assert!(artifacts::load(&artifact.path).is_err());
}

#[test]
fn local_directory_wins_and_library_fallback_is_deduplicated() {
    let project = Project::new();
    project.write(
        "main.mml",
        "import leaf; import leaf; import std::io; func main() {}",
    );
    let local = project
        .write("leaf.mml", "func local() {}")
        .canonicalize()
        .unwrap();
    project.write("lib/leaf.mml", "func system() {}");
    project.write("lib/std/io.mml", "func io() {}");
    let plan = project.plan();
    assert_eq!(plan.targets.len(), 3);
    assert_eq!(plan.targets[plan.entry.0].requires.len(), 2);
    assert!(plan.targets.iter().any(|t| t.file == local));
    assert!(plan.targets.iter().any(|t| t.module_name == "std::io"));
}

#[test]
fn local_declaration_wins_over_library_source() {
    let project = Project::new();
    project.write("main.mml", "func main() {}");
    let artifact = project.build(count()).results[0]
        .artifact()
        .unwrap()
        .clone();
    fs::copy(&artifact.path, project.root.path().join("leaf.sym")).unwrap();
    project.write("lib/leaf.mml", "func system() {}");
    let resolver = ImportResolver {
        lib_dirs: vec![project.root.path().join("lib")],
    };
    let import = mlc_syntax::ImportModule::new(vec!["leaf".into()], false);
    assert_eq!(
        resolver
            .resolve(&project.root.path().join("main.mml"), &import)
            .unwrap(),
        project.root.path().join("leaf.sym").canonicalize().unwrap()
    );
}

#[test]
fn cycles_and_malformed_import_paths_are_rejected_before_execution() {
    let project = Project::new();
    project.write("main.mml", "import leaf; func main() {}");
    project.write("leaf.mml", "import main; func leaf() {}");
    let resolver = ImportResolver { lib_dirs: vec![] };
    let error = BuildPlan::discover(&project.root.path().join("main.mml"), &resolver).unwrap_err();
    assert!(error.contains("Import cycle"), "{error}");
    for segment in ["..", "a/b", "a.b", "C:", ""] {
        let import = mlc_syntax::ImportModule::new(vec![segment.into()], false);
        assert!(
            resolver
                .resolve(&project.root.path().join("main.mml"), &import)
                .is_err()
        );
    }
}

#[test]
fn grouped_cache_commits_all_sections_and_repairs_damage() {
    let project = Project::new();
    project.write("main.mml", "import leaf; func main() {}");
    project.write(
        "leaf.mml",
        r#"doc { summary: "Identity" } export func<T> id(x:T)->T { return x; }"#,
    );
    let run = || {
        let report = build_grouped(
            project.plan(),
            vec![vec![0, 1]],
            project.options(),
            |req| {
                Ok(CompileOutput {
                    summary: Default::default(),
                    ir: Some(format!(
                        "define i32 @test{}() {{ ret i32 0 }}",
                        req.target.id.0
                    )),
                    global_init: None,
                })
            },
            |_, _| {},
        )
        .unwrap();
        assert!(report.succeeded());
        assert_eq!(report.objects.len(), 1);
        report
    };
    let first = run();
    assert_eq!(built(&first), 2);
    let sym = &first.results[0].artifact().unwrap().path;
    let mg = sym.with_extension(mlc_manifest::GENERIC_EXTENSION);
    let docs = sym.with_extension(mlc_manifest::DOC_EXTENSION);
    assert!(mg.is_file() && docs.is_file());
    assert_eq!(built(&run()), 0);
    for path in [sym, &mg, &docs, &first.objects[0]] {
        fs::write(path, b"damaged").unwrap();
        assert_eq!(built(&run()), 2);
        assert_eq!(built(&run()), 0);
    }
    project.write("leaf.mml", "export func id(x:i32)->i32 {return x;}");
    assert_eq!(built(&run()), 2);
    assert!(!mg.exists() && !docs.exists());
}
