//! Real Windows executable: language array -> printf declaration -> LLVM -> CRT -> stdout.
#![cfg(windows)]

mod support;
use mlc_builder::{
    artifacts,
    config::GlobalConfig,
    llvm::IrCompiler,
    paths::PathResolver,
    plan::{BuildPlan, TargetInput},
};
use mlc_codegen::IrGenerator;
use mlc_semantic::{
    ast::{
        AbstractSyntaxTree,
        config::{FileId, GlobalConfig as SemanticConfig},
        symbols::PackageSymbolTable,
    },
};
use mlc_diagnostic::{error::ErrorHandle, warning::WarningHandle};
use std::{path::PathBuf, process::Command};

#[test]
fn hello_world_array_printf_compiles_links_runs_and_matches_stdout() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut paths = PathResolver::new(
        &support::library().join("mlc.exe"),
        &root,
        None,
        &GlobalConfig::default(),
    )
    .unwrap();
    paths.package_root = support::library();
    paths.resolve_packages().unwrap();
    let plan = BuildPlan::discover_with_paths(&root.join("tests/fixtures/hello_world.mml"), &paths)
        .unwrap();
    let mut package = PackageSymbolTable::new();
    let mut asts = vec![];
    for id in &plan.order {
        let target = &plan.targets[id.0];
        let module = match &target.input {
            TargetInput::Source { module, .. } => module.clone(),
            TargetInput::Builtin(module) => module.declarations(),
            TargetInput::Declaration(_) => artifacts::load(&target.file)
                .unwrap()
                .manifest
                .symbols
                .declarations(),
        };
        let file = target.file.to_string_lossy().into_owned();
        let mut config = SemanticConfig::for_file(
            FileId::from_target(id.0),
            vec![],
            target.module_name.clone(),
            file.clone(),
            ErrorHandle::new(file.clone()),
            WarningHandle::new(file),
        );
        target.input.configure_builtins(&mut config);
        package.set_imports(
            FileId::from_target(id.0),
            plan.visible_imports(*id)
                .into_iter()
                .map(|id| FileId::from_target(id.0)),
        );
        let mut ast = AbstractSyntaxTree::new(config, module, target.usings.clone());
        ast.export(&mut package);
        if matches!(target.input, TargetInput::Source { .. }) {
            ast.analysis(&mut package);
        }
        assert!(!ast.config.is_poisoned(), "{:?}", ast.config.error_handle());
        asts.push(ast);
    }
    let triplet = mlc_manifest::Target::default().triplet();
    let mut generator = IrGenerator::new(triplet.into());
    for ast in asts {
        generator.generate_globals(ast.config.file_id(), &package);
        for function in ast.body {
            generator.generate(&package, function);
        }
    }
    let ir = generator.finish().unwrap();
    assert!(ir.contains("declare i32 @\"printf\"(ptr"), "{ir}");
    assert!(!ir.contains("define i32 @\"printf\""), "{ir}");
    let output = tempfile::tempdir().unwrap();
    let object = output.path().join("hello.obj");
    let executable = output.path().join("hello.exe");
    IrCompiler::init(triplet)
        .unwrap()
        .emit(ir, &object)
        .unwrap();

    // Link directly with the production MSVC/UCRT argument table.
    let link = support::link(std::slice::from_ref(&object), &executable);
    assert!(
        link.status.success(),
        "Link failed:\n{}\n{}",
        String::from_utf8_lossy(&link.stdout),
        String::from_utf8_lossy(&link.stderr)
    );
    let run = Command::new(executable).output().unwrap();
    assert_eq!(
        run.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"Hello World!\r\n");
    assert!(
        run.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
}
