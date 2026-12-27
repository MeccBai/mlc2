use super::*;

#[test]
fn workers_reuse_threads_across_parallel_waves_and_publish_once() {
    use std::{
        collections::HashSet,
        sync::{Condvar, Mutex},
        thread,
        time::Duration,
    };

    let project = Project::new();
    project.write("main.mml", "import c; import d; func main() {}");
    for module in ["c", "d"] {
        project.write(&format!("{module}.mml"), "import a; import b;");
    }
    for module in ["a", "b"] {
        project.write(&format!("{module}.mml"), "import leaf;");
    }
    project.write("leaf.mml", "export func leaf() {}");

    let waves = Mutex::new([HashSet::new(), HashSet::new()]);
    let changed = Condvar::new();
    let seen = Mutex::new(HashSet::new());
    let plan = project.plan();
    let names: Vec<_> = plan.targets.iter().map(|t| t.module_name.clone()).collect();
    let report = build_with_progress(
        plan,
        project.options(),
        |request| {
            let target = request.target;
            assert_eq!(request.dependencies.len(), target.requires.len());
            for (id, dependency) in target.requires.iter().zip(request.dependencies) {
                assert_eq!(dependency.module_name, names[id.0]);
                assert!(!dependency.hash.symbols_hash.is_empty());
            }
            let wave = match target.module_name.as_str() {
                "a" | "b" => Some(0),
                "c" | "d" => Some(1),
                _ => None,
            };
            if let Some(i) = wave {
                let mut ids = waves.lock().unwrap();
                assert!(ids[i].insert(thread::current().id()));
                changed.notify_all();
                let (ids, _) = changed
                    .wait_timeout_while(ids, Duration::from_secs(5), |ids| ids[i].len() < 2)
                    .unwrap();
                assert_eq!(ids[i].len(), 2);
            }
            Ok(CompileOutput {
                summary: Default::default(),
                ir: None,
                global_init: None,
            })
        },
        |target, _| assert!(seen.lock().unwrap().insert(target.id)),
    )
    .unwrap();
    assert!(report.succeeded(), "{report:?}");
    assert_eq!(seen.into_inner().unwrap().len(), 6);
    let [first, second] = waves.into_inner().unwrap();
    assert_eq!(first, second);
}

#[test]
fn metadata_failure_blocks_the_entire_consumer_chain() {
    for workers in [1, 4] {
        let project = Project::new();
        project.write("main.mml", "import middle; func main() {}");
        project.write("middle.mml", "import leaf;");
        project.write("leaf.mml", "export func leaf() {}");
        let mut options = project.options();
        options.workers = workers;
        let plan = project.plan();
        let main = plan.entry;
        let middle = plan.targets[main.0].requires[0];
        let leaf = plan.targets[middle.0].requires[0];
        let report = build(plan, options, |request| {
            assert_eq!(request.target.id, leaf);
            Err("failed before metadata publication".into())
        })
        .unwrap();
        assert!(!report.succeeded());
        assert!(matches!(report.results[leaf.0], NodeResult::Failed { .. }));
        for (node, predecessor) in [(middle, leaf), (main, middle)] {
            assert!(matches!(
                &report.results[node.0],
                NodeResult::Blocked { dependencies, .. } if dependencies == &[predecessor]
            ));
        }
    }
}

#[test]
fn llvm_failure_preserves_ready_consumers_and_only_rebuilds_the_failed_object() {
    for workers in [1, 4] {
        let project = Project::new();
        project.write("main.mml", "import leaf; func main() {}");
        project.write("leaf.mml", "export func leaf() {}");
        let mut options = project.options();
        options.workers = workers;
        let plan = project.plan();
        let main = plan.entry;
        let leaf = plan.targets[main.0].requires[0];
        let run = |broken| {
            build(plan.clone(), options.clone(), |request| {
                let ir = if request.target.id == leaf {
                    if broken {
                        "define void @leaf() { ret missing }"
                    } else {
                        "define void @leaf() { ret void }"
                    }
                } else {
                    assert!(broken, "the consumer should reuse its object after repair");
                    assert_eq!(request.dependencies[0].module_name, "leaf");
                    "define i32 @main() { ret i32 0 }"
                };
                Ok(CompileOutput {
                    summary: Default::default(),
                    ir: Some(ir.into()),
                    global_init: None,
                })
            })
            .unwrap()
        };
        let failed = run(true);
        assert!(!failed.succeeded());
        assert!(matches!(failed.results[leaf.0], NodeResult::Failed { .. }));
        assert!(matches!(failed.results[main.0], NodeResult::Built(_)));
        let repaired = run(false);
        assert!(repaired.succeeded(), "{repaired:?}");
        assert!(matches!(repaired.results[leaf.0], NodeResult::Built(_)));
        assert!(matches!(repaired.results[main.0], NodeResult::Cached(_)));
        assert_eq!(repaired.objects.len(), 2);
        let provider = repaired.results[leaf.0].artifact().unwrap();
        let consumer = failed.results[main.0].artifact().unwrap();
        assert_eq!(
            consumer.manifest.config.dependencies["leaf"],
            provider.manifest.dependency_hash().unwrap()
        );
    }
}

#[test]
fn single_worker_runs_on_caller_and_zero_workers_are_invalid() {
    let project = Project::new();
    project.write("main.mml", "import leaf; func main() {}");
    project.write("leaf.mml", "export func leaf() {}");
    let mut options = project.options();
    options.workers = 0;
    assert!(build(project.plan(), options.clone(), |_| unreachable!()).is_err());
    options.workers = 1;
    let caller = std::thread::current().id();
    let report = build(project.plan(), options, |_| {
        assert_eq!(std::thread::current().id(), caller);
        Ok(CompileOutput {
            summary: Default::default(),
            ir: None,
            global_init: None,
        })
    })
    .unwrap();
    assert_eq!(built(&report), 2);
}

#[test]
fn panicking_task_releases_waiting_workers_and_propagates() {
    let project = Project::new();
    project.write("main.mml", "import leaf; func main() {}");
    project.write("leaf.mml", "export func leaf() {}");
    let plan = project.plan();
    let options = project.options();
    let panic = std::panic::catch_unwind(|| {
        let _ = build(plan, options, |_| panic!("failed worker"));
    });
    assert!(panic.is_err());
}

#[test]
fn ready_group_publishes_while_consumer_is_still_compiling() {
    use std::time::{Duration, Instant};

    for workers in [1, 2] {
        let project = Project::new();
        project.write("main.mml", "import a; import b; func main() {}");
        project.write("a.mml", "export func a() {}");
        project.write("b.mml", "export func b() {}");
        let plan = project.plan();
        let entry = plan.entry;
        let members = plan.targets[entry.0]
            .requires
            .iter()
            .map(|id| id.0)
            .collect();
        let mut options = project.options();
        options.workers = workers;
        let output = options.output.join(".cgu");
        let completed = count();
        let report = build_grouped(
            plan,
            vec![members],
            options,
            |req| {
                if req.target.id == entry {
                    // No path to completion if a group still waits for the whole graph.
                    let start = Instant::now();
                    while !fs::read_dir(&output).unwrap().any(|entry| {
                        entry
                            .unwrap()
                            .path()
                            .extension()
                            .is_some_and(|ext| ext == mlc_manifest::SYMBOL_EXTENSION)
                    }) {
                        assert!(
                            start.elapsed() < Duration::from_secs(5),
                            "CGU held behind consumer"
                        );
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
                Ok(CompileOutput {
                    summary: Default::default(),
                    ir: Some(format!(
                        "define i32 @f{}() {{ ret i32 0 }}",
                        req.target.id.0
                    )),
                    global_init: None,
                })
            },
            |_, _| {
                completed.fetch_add(1, Ordering::Relaxed);
            },
        )
        .unwrap();
        assert!(report.succeeded(), "{report:?}");
        assert_eq!(completed.load(Ordering::Relaxed), 3);
        assert_eq!(report.objects.len(), 2);
    }
}

#[test]
fn failed_member_keeps_incomplete_group_out_of_cache() {
    let project = Project::new();
    project.write("main.mml", "import leaf; func main() {}");
    project.write("leaf.mml", "export func leaf() {}");
    let plan = project.plan();
    let entry = plan.entry;
    let report = build_grouped(
        plan,
        vec![vec![0, 1]],
        project.options(),
        |req| {
            if req.target.id == entry {
                return Err("member failed".into());
            }
            Ok(CompileOutput {
                summary: Default::default(),
                ir: Some("define i32 @leaf() { ret i32 0 }".into()),
                global_init: None,
            })
        },
        |_, _| {},
    )
    .unwrap();
    assert!(
        matches!(&report.results[entry.0],NodeResult::Failed{error,..} if error.contains("member failed"))
    );
    assert!(report.objects.is_empty());
    assert_eq!(
        fs::read_dir(project.options().output.join(".cgu"))
            .unwrap()
            .count(),
        0
    );
}
