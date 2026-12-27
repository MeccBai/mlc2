use super::*;

#[test]
fn type_name_calls_are_not_builtin_conversions() {
    for name in ["i8", "i32", "u64", "f64"] {
        let root = tempfile::tempdir().unwrap();
        let entry = root.path().join("main.mml");
        std::fs::write(
            &entry,
            format!("func main() -> i32 {{ var value = {name}(1); return 0; }}"),
        )
        .unwrap();
        let plan = super::test_support::plan(&entry);
        let error = generate(
            &plan,
            mlc_manifest::Target::default().triplet(),
            TargetKind::Bin,
        )
        .err()
        .expect("legacy conversion must fail before linking");
        assert!(error.contains("Unknown function"), "{error}");
    }
}

#[test]
fn builtins_lower_without_external_language_symbols() {
    let root = tempfile::tempdir().unwrap();
    let entry = root.path().join("main.mml");
    std::fs::write(
        &entry,
        "import std::mem; #[c_abi, unsafe]# func main() -> i32 { var p:res $mut i32 = std::mem::alloc<i32>(2); $p = 42; \
         var value = $p; var narrow:i8 = cast<i8>(300); \
         var wide = cast<i32>(narrow); std::mem::dealloc<i32>(p); return value + wide; }",
    )
    .unwrap();
    let plan = super::test_support::plan(&entry);
    let generated = generate(
        &plan,
        mlc_manifest::Target::default().triplet(),
        TargetKind::Bin,
    )
    .unwrap();
    let ir = &generated.modules[0].1;
    assert!(ir.contains("declare ptr @malloc(i64)"), "{ir}");
    assert!(ir.contains("declare void @free(ptr)"), "{ir}");
    assert!(ir.contains("trunc i32") && ir.contains("to i8"), "{ir}");
    assert!(!ir.contains("declare i8 @\"main::"), "{ir}");
    let object = root.path().join("main.obj");
    mlc_builder::llvm::IrCompiler::init(mlc_manifest::Target::default().triplet())
        .unwrap()
        .emit(ir.clone(), &object)
        .unwrap();
    #[cfg(windows)]
    {
        let executable = root.path().join("main.exe");
        let output = super::test_support::link(std::slice::from_ref(&object), &executable);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            std::process::Command::new(executable)
                .status()
                .unwrap()
                .code(),
            Some(86)
        );
    }
}

#[test]
fn builtin_arguments_are_validated_before_generation() {
    for statement in [
        "var p = std::mem::alloc<i32>();",
        "var p = std::mem::alloc<i32>(-1);",
        "var p = std::mem::alloc<i32>(1.5);",
        "var p = std::mem::alloc<i32,i8>(1);",
        "std::mem::dealloc<i32>(1);",
        "var p = std::mem::alloc<i32>(1); std::mem::dealloc<i8>(p);",
        "var c = cast<i32>();",
    ] {
        let root = tempfile::tempdir().unwrap();
        let entry = root.path().join("main.mml");
        std::fs::write(
            &entry,
            format!("import std::mem; #[unsafe]# func main() -> i32 {{ {statement} return 0; }}"),
        )
        .unwrap();
        let plan = super::test_support::plan(&entry);
        assert!(
            generate(
                &plan,
                mlc_manifest::Target::default().triplet(),
                TargetKind::Bin
            )
            .is_err(),
            "{statement}"
        );
    }
}

#[test]
fn builtin_casts_and_generic_allocations_pass_llvm_verification() {
    let root = tempfile::tempdir().unwrap();
    let entry = root.path().join("main.mml");
    std::fs::write(
        &entry,
        "import std::mem; #[unsafe]# func<T> make(n:i32) -> res $mut T { return std::mem::alloc<T>(n); } \
         #[unsafe]# func main() -> i32 { var p:res $mut i32 = make<i32>(1); $p = 10; std::mem::dealloc<i32>(p); \
         var v = 300; var narrow = cast<i8>(v); var f = cast<f64>(v); \
         var single = cast<f32>(f); var integer = cast<i32>(single); \
         var big = cast<i64>(4294967296); const folded:i8 = cast<i8>(300); \
         return integer; }",
    )
    .unwrap();
    let plan = super::test_support::plan(&entry);
    let generated = generate(
        &plan,
        mlc_manifest::Target::default().triplet(),
        TargetKind::Bin,
    )
    .unwrap();
    let compiler =
        mlc_builder::llvm::IrCompiler::init(mlc_manifest::Target::default().triplet()).unwrap();
    for (id, ir) in generated.modules {
        assert!(ir.contains("trunc i32"), "{ir}");
        compiler
            .emit(ir, &root.path().join(format!("module{id}.obj")))
            .unwrap();
    }
    let instances = generated.supplement.unwrap();
    assert!(instances.contains("declare void @abort() noreturn nounwind"));
    assert!(instances.contains("icmp ne ptr"));
    assert!(instances.contains("call void @\"abort\"()"));
    assert!(instances.contains("unreachable"));
    assert!(!instances.contains("phi ptr"));
    compiler
        .emit(instances, &root.path().join("instances.obj"))
        .unwrap();
}

#[test]
fn multilevel_reference_reads_and_writes_generate_valid_ir() {
    let root = tempfile::tempdir().unwrap();
    let entry = root.path().join("main.mml");
    std::fs::write(
        &entry,
        "func main() -> i32 { var a = 10; var p = @mut a; var q = @mut p; \
         $$q = 20; var r = @mut q; $$$r = 30; var copy = $$$r; return $$q; }",
    )
    .unwrap();
    let plan = super::test_support::plan(&entry);
    let generated = generate(
        &plan,
        mlc_manifest::Target::default().triplet(),
        TargetKind::Bin,
    )
    .unwrap();
    let ir = &generated.modules[0].1;
    assert!(ir.matches("load ptr").count() >= 5, "{ir}");
    assert!(ir.contains("load i32"), "{ir}");
    assert!(ir.contains("store i32"), "{ir}");
    mlc_builder::llvm::IrCompiler::init(mlc_manifest::Target::default().triplet())
        .unwrap()
        .emit(ir.clone(), &root.path().join("main.obj"))
        .unwrap();
}

#[test]
fn constant_integer_narrowing_reports_out_of_range() {
    for (statement, valid) in [
        ("var c:i8 = 300;", false),
        ("var c:i8 = 100+200;", false),
        ("var c:i8 = 127;", true),
        ("var c:i8 = -128;", true),
        ("var c:i8 = -129;", false),
        ("var c:u8 = 255;", true),
        ("var c:u8 = 256;", false),
        ("var c:u8 = -1;", false),
        ("var c:[i8:2] = [1,300];", false),
        ("var c:i8 = 0; c = 300;", false),
    ] {
        let root = tempfile::tempdir().unwrap();
        let entry = root.path().join("main.mml");
        std::fs::write(
            &entry,
            format!("func main() -> i32 {{ {statement} return 0; }}"),
        )
        .unwrap();
        let plan = super::test_support::plan(&entry);
        let result = generate(
            &plan,
            mlc_manifest::Target::default().triplet(),
            TargetKind::Bin,
        );
        if valid {
            assert!(result.is_ok(), "{statement}: {:?}", result.err());
        } else {
            let error = result.err().expect("out-of-range constant must fail");
            assert!(error.contains("out of range"), "{statement}: {error}");
        }
    }
}

#[test]
fn array_initializers_allow_missing_elements_and_reject_braces_and_excess() {
    for (initializer, valid) in [
        ("[]", true),
        ("[1,2]", true),
        ("[1,2,3]", true),
        ("[1,2,3,4]", false),
        ("{}", false),
    ] {
        let root = tempfile::tempdir().unwrap();
        let entry = root.path().join("main.mml");
        std::fs::write(
            &entry,
            format!("func main() -> i32 {{ var t:[i32:3] = {initializer}; return 0; }}"),
        )
        .unwrap();
        let plan = super::test_support::plan(&entry);
        let result = generate(
            &plan,
            mlc_manifest::Target::default().triplet(),
            TargetKind::Bin,
        );
        if valid {
            let generated = result.unwrap();
            assert!(generated.modules[0].1.contains("llvm.memset.p0.i64"));
        } else {
            let error = result.err().expect("invalid initialization must fail");
            if initializer == "{}" {
                assert!(error.contains("Array initializers must use"), "{error}");
            }
        }
    }
}

#[test]
fn parallel_frontier_preserves_summary_and_linkage_order() {
    let root = tempfile::tempdir().unwrap();
    let entry = root.path().join("main.mml");
    std::fs::write(
        &entry,
        "import left; import right; func main()->i32{return left::read()+right::read();}",
    )
    .unwrap();
    for (name, value) in [("left", 1), ("right", 2)] {
        std::fs::write(
            root.path().join(format!("{name}.mml")),
            format!("export global const k={value}; export func read()->i32{{return k;}}"),
        )
        .unwrap();
    }
    let plan = BuildPlan::discover(
        &entry,
        &mlc_builder::plan::ImportResolver { lib_dirs: vec![] },
    )
    .unwrap();
    let build = |threads| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(|| {
                generate(
                    &plan,
                    mlc_manifest::Target::default().triplet(),
                    TargetKind::Bin,
                )
            })
            .unwrap()
    };
    let serial = build(1);
    let parallel = build(2);
    assert_eq!(serial.summaries, parallel.summaries);
    assert_eq!(serial.modules, parallel.modules);
    assert_eq!(
        parallel
            .summaries
            .iter()
            .filter(|s| !s.global_signatures.is_empty())
            .count(),
        2
    );
}

#[test]
fn exported_globals_use_resolved_signatures_and_shared_instance_storage() {
    let root = tempfile::tempdir().unwrap();
    let entry = root.path().join("main.mml");
    let data = root.path().join("data.mml");
    std::fs::write(
        &entry,
        "import data; func main()->i32{return data::k-data::read<i32>(0);}",
    )
    .unwrap();
    let build = |value, constant: &str| {
        std::fs::write(&data, format!(
            "global val x:i32={value}; export global const k={constant}; global val private_value=42; export func<T> read(v:T)->i32{{return private_value;}}"
        )).unwrap();
        let plan = super::test_support::plan(&entry);
        let output = generate(
            &plan,
            mlc_manifest::Target::default().triplet(),
            TargetKind::Bin,
        )
        .unwrap();
        let supplement = output.supplement.unwrap();
        assert!(
            supplement.contains(r#"@"data::private_value" = external global i32"#),
            "{supplement}"
        );
        let signatures = output
            .summaries
            .into_iter()
            .map(|s| s.global_signatures)
            .find(|m| !m.is_empty())
            .unwrap();
        assert_eq!(signatures.len(), 1);
        signatures
    };
    let before = build(41, "1+2");
    assert_eq!(before, build(40, "3"));
    assert_ne!(before, build(40, "4"));
}

#[test]
fn local_generic_instance_is_defined_only_in_supplement() {
    let root = tempfile::tempdir().unwrap();
    let entry = root.path().join("main.mml");
    std::fs::write(
        &entry,
        "func<ty> swap(a:$mut ty,b:$mut ty) { \
         var temp = $a; $a = $b; $b = temp; } \
         func main() -> i32 { var a = 10; var b = 20; \
         swap<i32>(@mut a,@mut b); swap<i32>(@mut a,@mut b); return 0; }",
    )
    .unwrap();
    let plan = super::test_support::plan(&entry);
    let generated = generate(
        &plan,
        mlc_manifest::Target::default().triplet(),
        TargetKind::Bin,
    )
    .unwrap();
    let symbol = "@\"main::swap<i32>\"";
    let definitions = |ir: &str| {
        ir.lines()
            .filter(|line| line.starts_with("define ") && line.contains(symbol))
            .count()
    };
    assert_eq!(generated.modules.len(), 1);
    let module = &generated.modules[0].1;
    assert_eq!(definitions(module), 0, "{module}");
    assert!(
        module
            .lines()
            .any(|line| line.starts_with("declare ") && line.contains(symbol)),
        "{module}"
    );
    let supplement = generated.supplement.unwrap();
    assert_eq!(definitions(&supplement), 1, "{supplement}");
}

#[test]
fn control_flow_preserves_side_effects_and_unmatched_match_fallthrough() {
    let root = tempfile::tempdir().unwrap();
    let entry = root.path().join("main.mml");
    std::fs::write(
        &entry,
        r#"
        func touch(p:$mut i32) -> bool { $p = $p+1; return true; }
        func main() -> i32 {
            var hits = 0;
            if (1 < 2) { hits = hits+1; } else { hits = hits+100; }
            if (false && touch(@mut hits)) { hits = hits+100; }
            while (false) { touch(@mut hits); }
            for i in test_range(3, 1) { touch(@mut hits); }
            for j in test_range(0, 3) {
                match (99) { 1 => { break; }, _ => {} }
                hits = hits+1;
            }
            match (2) { _ => { hits = hits+100; }, 2 => { hits = hits+1; } }
            if (touch(@mut hits) || true) { hits = hits+1; }
            return hits-7;
        }
    "#,
    )
    .unwrap();
    let source = std::fs::read_to_string(&entry).unwrap();
    if source.contains("test_range(") {
        std::fs::write(
            &entry,
            source + include_str!("../../../tests/fixtures/iterator.mml"),
        )
        .unwrap();
    }
    let plan = super::test_support::plan(&entry);
    let generated = generate(
        &plan,
        mlc_manifest::Target::default().triplet(),
        TargetKind::Bin,
    )
    .unwrap();
    let compiler =
        mlc_builder::llvm::IrCompiler::init(mlc_manifest::Target::default().triplet()).unwrap();
    let mut objects = Vec::new();
    let mut modules = generated.modules;
    if let Some(ir) = generated.supplement {
        modules.push((usize::MAX, ir));
    }
    for (id, ir) in modules {
        let object = root.path().join(format!("module{id}.obj"));
        compiler.emit(ir, &object).unwrap();
        objects.push(object);
    }
    #[cfg(windows)]
    {
        let executable = root.path().join("main.exe");
        let output = super::test_support::link(&objects, &executable);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            std::process::Command::new(executable)
                .status()
                .unwrap()
                .code(),
            Some(0)
        );
    }
}
