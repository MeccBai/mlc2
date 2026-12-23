use super::*;
use mlc_builder::plan::ImportResolver;
use mlc_semantic::ast::symbol_name::SymbolName;

#[test]
fn static_initializers_follow_dependencies_and_run_only_once() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(
        root.path().join("dep.mml"),
        "global val value = [initialize(), 2]; \
         global const offset = base+1; global const base = 5; \
         func initialize() -> i32 { return 7; } \
         export func read() -> i32 { return offset+1; } \
         export func get() -> i32 { return value[0]; }",
    )
    .unwrap();
    std::fs::write(
        root.path().join("middle.mml"),
        "import dep; global val value = dep::read(); export func get() -> i32 { return value; }",
    )
    .unwrap();
    let entry = root.path().join("library.mml");
    std::fs::write(
        &entry,
        "import dep; import middle; global val value = dep::read(); \
         #[c_abi]# export func answer() -> i32 { return middle::get()+dep::get()+value-7; }",
    )
    .unwrap();
    let plan = BuildPlan::discover(&entry, &ImportResolver { lib_dirs: vec![] }).unwrap();
    let generated = generate(
        &plan,
        mlc_manifest::Target::default().triplet(),
        TargetKind::Static,
    )
    .unwrap();
    assert!(generated.supplement.is_none());
    let root_init = SymbolName::module_initializer("library");
    let dep_init = SymbolName::module_initializer("dep");
    let compiler =
        mlc_builder::llvm::IrCompiler::init(mlc_manifest::Target::default().triplet()).unwrap();
    let mut objects = vec![];
    for (id, ir) in generated.modules {
        assert!(!ir.contains("@llvm.global_ctors"));
        assert!(ir.contains("internal global i1 false"));
        let object = root.path().join(format!("module{id}.obj"));
        // Instrument the dependency in the test harness. MML globals are immutable.
        let ir = if plan.targets[id].module_name == "dep" {
            let call = r#"call i32 @"dep::initialize"()"#;
            assert!(ir.contains(call), "{ir}");
            ir.replace(call, "call i32 @probe()") + "\ndeclare i32 @probe()\n"
        } else {
            ir
        };
        compiler.emit(ir, &object).unwrap();
        objects.push(object);
    }
    #[cfg(windows)]
    {
        let archive = root.path().join("library.lib");
        let output = std::process::Command::new("llvm-ar")
            .arg("rcs")
            .arg(&archive)
            .args(&objects)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let caller = format!(
            "declare void @\"{root_init}\"()\ndeclare void @\"{dep_init}\"()\ndeclare i32 @answer()\n@count = internal global i32 0\ndefine i32 @probe() {{\n %n = load i32, ptr @count\n %next = add i32 %n, 1\n store i32 %next, ptr @count\n ret i32 7\n}}\n\
            define i32 @main() {{\nentry:\n call void @\"{root_init}\"()\n call void @\"{root_init}\"()\n call void @\"{dep_init}\"()\n\
            %value = call i32 @answer()\n %count = load i32, ptr @count\n %v = icmp eq i32 %value, 14\n\
            %c = icmp eq i32 %count, 1\n %ok = and i1 %v, %c\n %status = select i1 %ok, i32 0, i32 1\n ret i32 %status\n}}\n"
        );
        let object = root.path().join("caller.obj");
        compiler.emit(caller, &object).unwrap();
        let executable = root.path().join("caller.exe");
        let output = super::test_support::link(&[object, archive], &executable);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            std::process::Command::new(executable)
                .status()
                .unwrap()
                .success()
        );
    }
}

#[test]
fn initializer_names_are_stable_and_collision_free() {
    assert_eq!(
        SymbolName::module_initializer("std::io"),
        SymbolName::module_initializer("std::io")
    );
    assert_ne!(
        SymbolName::module_initializer("a::b"),
        SymbolName::module_initializer("a_b")
    );
}

#[test]
fn prebuilt_imports_keep_global_init_metadata_and_startup_calls() {
    use mlc_builder::schedule::{self, BuildOptions, CompileOutput};
    use std::collections::HashMap;
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("library.mml");
    std::fs::write(
        &source,
        "global val value = 7; export func get() -> i32 { return value; } export func pure_value()->i32{return 7;}",
    )
    .unwrap();
    let resolver = ImportResolver { lib_dirs: vec![] };
    let plan = BuildPlan::discover(&source, &resolver).unwrap();
    let generated = generate(
        &plan,
        mlc_manifest::Target::default().triplet(),
        TargetKind::Static,
    )
    .unwrap();
    let modules: HashMap<_, _> = generated.modules.into_iter().collect();
    let inits: HashMap<_, _> = generated.global_inits.into_iter().collect();
    let output = root.path().join("objects");
    let report = schedule::build(
        plan,
        BuildOptions {
            mode: Default::default(),
            module_options: Default::default(),
            output: output.clone(),
            target: mlc_manifest::Target::default().triplet().into(),
            compiler_id: "startup-test".into(),
            compiler_options: vec![],
            module_fingerprints: Default::default(),
            workers: 1,
        },
        move |request| {
            Ok(CompileOutput {
                summary: generated.summaries[request.target.id.0].clone(),
                ir: modules.get(&request.target.id.0).cloned(),
                global_init: inits.get(&request.target.id.0).cloned(),
            })
        },
    )
    .unwrap();
    assert!(report.succeeded(), "{report:?}");
    let artifact = report.results[0].artifact().unwrap();
    let init = artifact.manifest.config.global_init.clone().unwrap();
    let reloaded = mlc_builder::artifacts::load(&artifact.path).unwrap();
    assert_eq!(reloaded.manifest.config.global_init.as_ref(), Some(&init));
    let entry = output.join("main.mml");
    std::fs::write(
        &entry,
        "import library; global val invalid=library::get();func main(){}",
    )
    .unwrap();
    let invalid = BuildPlan::discover(&entry, &resolver).unwrap();
    let err = generate(
        &invalid,
        mlc_manifest::Target::default().triplet(),
        TargetKind::Bin,
    )
    .err()
    .unwrap();
    assert!(
        err.to_string().contains("Global initializer cannot call"),
        "{err}"
    );
    std::fs::write(
        &entry,
        "import library; global val ok=library::pure_value(); func main() -> i32 { return library::get()+ok; }",
    )
    .unwrap();
    let plan = BuildPlan::discover(&entry, &resolver).unwrap();
    let generated = generate(
        &plan,
        mlc_manifest::Target::default().triplet(),
        TargetKind::Bin,
    )
    .unwrap();
    assert_eq!(generated.modules.len(), 1);
    let ir = &generated.modules[0].1;
    assert!(ir.contains(&format!("call void @\"{init}\"()")), "{ir}");
    let compiler =
        mlc_builder::llvm::IrCompiler::init(mlc_manifest::Target::default().triplet()).unwrap();
    compiler
        .emit(ir.clone(), &root.path().join("consumer.obj"))
        .unwrap();
    compiler
        .emit(
            generated.supplement.unwrap(),
            &root.path().join("entry.obj"),
        )
        .unwrap();
}

#[test]
fn windows_dll_exports_only_explicit_project_functions() {
    let root = tempfile::tempdir().unwrap();
    let lib = root.path().join("vendor");
    std::fs::create_dir(&lib).unwrap();
    let entry = root.path().join("library.mml");
    std::fs::write(
        lib.join("dep.mml"),
        "export func external() -> i32 { return 40; }",
    )
    .unwrap();
    std::fs::write(
        root.path().join("local.mml"),
        "export func local_value() -> i32 { return 2; }",
    )
    .unwrap();
    std::fs::write(&entry, "import dep; import local; func hidden() -> i32 { return dep::external(); } #[c_abi]# export func answer() -> i32 { return hidden()+local::local_value(); }").unwrap();
    let plan = BuildPlan::discover(
        &entry,
        &ImportResolver {
            lib_dirs: vec![lib],
        },
    )
    .unwrap();
    let generated = generate(&plan, "x86_64-pc-windows-msvc", TargetKind::Shared).unwrap();
    let ir = generated
        .modules
        .into_iter()
        .map(|(_, ir)| ir)
        .collect::<String>()
        + &generated.supplement.unwrap();
    let exports: Vec<_> = ir.lines().filter(|s| s.contains("dllexport")).collect();
    assert_eq!(exports.len(), 2, "{exports:?}");
    assert!(exports.iter().any(|s| s.contains("answer")));
    assert!(exports.iter().any(|s| s.contains("local::local_value")));
    assert!(ir.contains("dep::external"));
    assert!(ir.contains("library::hidden"));
}
