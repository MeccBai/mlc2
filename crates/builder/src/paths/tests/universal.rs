use super::*;
#[test]
fn project_target_universal_then_builtin_for_every_import() {
    use crate::plan::TargetInput;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let paths = PathResolver::standalone(
        &root.join("mlc.exe"),
        root,
        &GlobalConfig {
            lib_dirs: Some(vec![root.join("a"), root.join("b")]),
            ..Default::default()
        },
    )
    .unwrap();
    let entry = root.join("main.mml");
    for name in [
        "leaf",
        "std::bit",
        "std::meta",
        "std::ctfe",
        "std::atomic::intrinsics",
    ] {
        fs::write(&entry, format!("import {name};func main(){{}}")).unwrap();
        let relative = name.replace("::", "/") + ".mml";
        let candidates = [
            root.join(&relative),
            root.join("b").join(HOST_TRIPLET).join(&relative),
            root.join("a/universal").join(&relative),
            root.join("a").join(&relative),
        ];
        for path in &candidates {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "export func example(){}").unwrap();
        }
        for path in candidates {
            let plan = BuildPlan::discover_with_paths(&entry, &paths).unwrap();
            assert_eq!(plan.targets[1].file, path.canonicalize().unwrap());
            assert_eq!(plan.targets[1].module_name, name);
            fs::remove_file(path).unwrap();
        }
        let result = BuildPlan::discover_with_paths(&entry, &paths);
        if name == "leaf" {
            assert!(result.is_err());
        } else {
            assert!(matches!(
                result.unwrap().targets[1].input,
                TargetInput::Builtin(_)
            ));
        }
    }
}

#[test]
fn obsolete_installation_directories_are_not_searched() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir_all(root.path().join("lib").join(HOST_TRIPLET)).unwrap();
    fs::create_dir_all(root.path().join("objects/universal")).unwrap();
    fs::write(
        root.path().join("lib").join(HOST_TRIPLET).join("std.mml"),
        "export func old(){}",
    )
    .unwrap();
    fs::write(root.path().join("main.mml"), "import std;func main(){}").unwrap();
    let mut paths = PathResolver::standalone(
        &root.path().join("mlc.exe"),
        root.path(),
        &GlobalConfig::default(),
    )
    .unwrap();
    paths.package_root = root.path().to_owned();
    paths.requirements.clear();
    paths.resolve_packages().unwrap();
    let error = BuildPlan::discover_with_paths(&root.path().join("main.mml"), &paths)
        .unwrap_err()
        .to_string();
    assert!(error.contains("import std not found"), "{error}");
    assert!(!error.contains("objects/universal"), "{error}");
}
#[test]
fn package_declarations_use_portable_inputs_and_target_overrides() {
    use crate::packages::*;
    let root = tempfile::tempdir().unwrap();
    let source = root
        .path()
        .join("packages/c_std")
        .join(env!("CARGO_PKG_VERSION"))
        .join("source");
    fs::create_dir_all(source.join("c_std")).unwrap();
    fs::create_dir_all(source.join("targets").join(HOST_TRIPLET).join("c_std")).unwrap();
    fs::write(source.join("c_std/io.h"), "int32_t portable(void);").unwrap();
    fs::write(
        source.join("targets").join(HOST_TRIPLET).join("c_std/io.h"),
        "int32_t targeted(void);",
    )
    .unwrap();
    let registry = Registry {
        packages: vec![Package {
            name: "c_std".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            requires: vec![],
            public: vec!["*".into()],
            source: Some(Source {
                triplet: None,
                declaration_only: true,
            }),
            debug: None,
            release: None,
        }],
    };
    registry.save(root.path()).unwrap();
    let mut paths = PathResolver::standalone(
        &root.path().join("mlc.exe"),
        root.path(),
        &GlobalConfig::default(),
    )
    .unwrap();
    paths.package_root = root.path().to_owned();
    paths.requirements.retain(|r| r.name == "c_std");
    paths.resolve_packages().unwrap();
    fs::write(
        root.path().join("main.mml"),
        "import c_std::io;func main(){}",
    )
    .unwrap();
    assert!(
        BuildPlan::discover_with_paths(&root.path().join("main.mml"), &paths)
            .unwrap_err()
            .to_string()
            .contains("mlc setup")
    );
    prepare_declarations(&paths.toolchain_packages[0], HOST_TRIPLET).unwrap();
    let plan = BuildPlan::discover_with_paths(&root.path().join("main.mml"), &paths).unwrap();
    let declaration = plan
        .targets
        .iter()
        .find(|t| t.module_name == "c_std::io")
        .unwrap();
    let crate::plan::TargetInput::Declaration(artifact) = &declaration.input else {
        panic!("expected a package declaration");
    };
    assert_eq!(artifact.manifest.symbols.functions[0].name, "targeted");
    assert_eq!(artifact.manifest.config.target, HOST_TRIPLET);

    let declaration_file = &declaration.file;
    let bytes = fs::read(declaration_file).unwrap();
    fs::write(declaration_file, b"damaged").unwrap();
    let error = BuildPlan::discover_with_paths(&root.path().join("main.mml"), &paths)
        .unwrap_err()
        .to_string();
    assert!(error.contains("mlc setup"), "{error}");
    assert!(error.contains(&declaration_file.display().to_string()), "{error}");
    assert_eq!(fs::read(declaration_file).unwrap(), b"damaged");
    fs::write(declaration_file, bytes).unwrap();

    paths.toolchain_packages[0].package.public.clear();
    let error = BuildPlan::discover_with_paths(&root.path().join("main.mml"), &paths)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("Cannot import non-public library module: c_std::io"),
        "{error}"
    );
}
