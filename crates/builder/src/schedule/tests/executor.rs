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
    let report = build_with_progress(
        project.plan(),
        project.options(),
        |request| {
            let target = request.target;
            assert_eq!(request.dependencies.len(), target.requires.len());
            for dependency in &target.requires {
                assert!(seen.lock().unwrap().contains(dependency));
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
                return_sources: Default::default(),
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
            return_sources: Default::default(),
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
