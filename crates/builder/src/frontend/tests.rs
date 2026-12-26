use super::*;
use crate::plan::ImportResolver;

#[test]
fn shared_failed_instance_tracks_both_consumers_in_one_batch() {
    let dir = tempfile::tempdir().unwrap();
    for (file, source) in [
        ("main", "import right; import left;"),
        (
            "provider",
            "export func<T> bad(x:T)->i32{var y=1;val p=@y;y=2;return $p;}",
        ),
        (
            "left",
            "import provider; func f()->i32{return provider::bad(1);}",
        ),
        (
            "right",
            "import provider; func g()->i32{return provider::bad(2);}",
        ),
    ] {
        std::fs::write(dir.path().join(format!("{file}.mml")), source).unwrap();
    }
    let plan = BuildPlan::discover(
        &dir.path().join("main.mml"),
        &ImportResolver { lib_dirs: vec![] },
    )
    .unwrap();
    let analyze = |workers| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .unwrap()
            .install(|| {
                let mut pipeline = Pipeline::new(&plan, TargetLayout::default(), Mode::Compile);
                let mut package = PackageSymbolTable::new();
                let mut modules =
                    Pipeline::load(&plan, mlc_manifest::Target::host().triplet()).unwrap();
                let mut asts = vec![];
                for &id in &plan.order {
                    let target = &plan.targets[id.0];
                    let ast = pipeline.export(
                        &mut package,
                        id,
                        modules.remove(&id.0).unwrap(),
                        target.file.to_string_lossy().into_owned(),
                        false,
                        |_| {},
                    );
                    assert!(!ast.config.is_poisoned());
                    asts.push(ast);
                }
                let [provider, right, left, _entry] = asts.as_mut_slice() else {
                    panic!("expected a diamond of four modules");
                };
                pipeline.analyze(&mut package, provider).unwrap();
                pipeline
                    .analyze_modules(&mut package, &mut [right, left])
                    .unwrap_err()
            })
    };
    let serial = analyze(1);
    let parallel = analyze(4);
    assert_eq!(parallel.diagnostics.len(), 1);
    let error = &parallel.diagnostics[0];
    assert_eq!(error.render(), serial.diagnostics[0].render());
    assert!(error.source.as_ref().unwrap().file.ends_with("left.mml"));
    assert_eq!(error.related.len(), 2);
    assert!(error.related[0].1.file.ends_with("right.mml"));
    assert!(error.related[1].1.file.ends_with("provider.mml"));
}

#[test]
fn parallel_safety_checks_preserve_all_failures_and_instance_sites() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.mml");
    let source = r#"func first()->i32{var x=1;val p=@x;x=2;return $p;}
func<T> bad(t:T)->i32{var y=1;val p=@y;y=2;return $p;}
func main()->i32{return bad(1)+bad(2);}
func last()->i32{var z=1;val p=@z;z=2;return $p;}"#;
    std::fs::write(&entry, source).unwrap();
    let plan = BuildPlan::discover(&entry, &ImportResolver { lib_dirs: vec![] }).unwrap();
    let analyze = |workers| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .unwrap()
            .install(|| {
                let mut pipeline = Pipeline::new(&plan, TargetLayout::default(), Mode::Compile);
                let mut package = PackageSymbolTable::new();
                let mut modules =
                    Pipeline::load(&plan, mlc_manifest::Target::host().triplet()).unwrap();
                let mut ast = pipeline.export(
                    &mut package,
                    plan.entry,
                    modules.remove(&plan.entry.0).unwrap(),
                    entry.to_string_lossy().into_owned(),
                    false,
                    |_| {},
                );
                pipeline.analyze(&mut package, &mut ast).unwrap_err()
            })
    };

    let serial = analyze(1);
    let parallel = analyze(4);
    let render = |report: &Report| {
        report
            .diagnostics
            .iter()
            .map(|d| d.render())
            .collect::<Vec<_>>()
    };
    assert_eq!(render(&serial), render(&parallel));
    assert_eq!(
        parallel
            .diagnostics
            .iter()
            .map(|d| d.position().unwrap().0)
            .collect::<Vec<_>>(),
        [1, 3, 4],
    );
    let instance = &parallel.diagnostics[1];
    assert_eq!(
        &source[instance.source.as_ref().unwrap().span.clone()],
        "bad(1)"
    );
    assert_eq!(&source[instance.related[0].1.span.clone()], "bad(2)");
    assert_eq!(instance.related.len(), 2);
}
