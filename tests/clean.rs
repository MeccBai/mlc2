use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn clean(root: &Path, extra: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root)
        .arg("clean")
        .args(extra)
        .output()
        .unwrap()
}

#[test]
fn clean_removes_products_and_is_idempotent() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir_all(root.path().join("build/objects/release")).unwrap();
    fs::write(root.path().join("build/objects/release/main.obj"), "object").unwrap();
    fs::write(root.path().join("main.mml"), "func main(){}").unwrap();
    for _ in 0..2 {
        let result = clean(root.path(), &[]);
        assert!(result.status.success(), "{:?}", result);
        assert!(!root.path().join("build").exists());
        assert!(root.path().join("main.mml").is_file());
    }
}

#[test]
fn clean_respects_project_output_and_explicit_override() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("Project.toml"),
        "[Project]\nName='app'\nVersion='1'\nOutputDir='out'\nTargets=[]",
    )
    .unwrap();
    for directory in ["out", "custom", "build"] {
        fs::create_dir(root.path().join(directory)).unwrap();
    }
    assert!(clean(root.path(), &[]).status.success());
    assert!(!root.path().join("out").exists());
    assert!(clean(root.path(), &["-o", "custom"]).status.success());
    assert!(!root.path().join("custom").exists());
    assert!(root.path().join("build").is_dir());
}

#[test]
fn clean_rejects_project_parent_files_and_nested_projects() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("main.mml"), "func main(){}").unwrap();
    fs::create_dir(root.path().join("nested")).unwrap();
    fs::write(root.path().join("nested/Project.toml"), "").unwrap();
    for target in [".", "..", "main.mml", "nested"] {
        assert!(
            !clean(root.path(), &["-o", target]).status.success(),
            "{target}"
        );
    }
    assert!(root.path().join("main.mml").exists());
    assert!(root.path().join("nested/Project.toml").exists());
}

#[test]
fn clean_keeps_caches_until_all_is_requested() {
    let root = tempfile::tempdir().unwrap();
    let out = root.path().join("build");
    let kept = [
        "mlc.deps",
        ".syntax/source",
        "ctfe/target/hash/constant.obj",
        "objects/default/target/.frontend/ir",
        "objects/debug/target/main.sym",
        "objects/debug/target/main.mg",
        "objects/debug/target/main.mdoc",
    ];
    let removed = [
        "debug/main.exe",
        "default/main",
        "release/foo.a",
        "rel-with-info/main.pdb",
        "objects/debug/target/main.obj",
        "objects/default/target/main.o",
        "objects/debug/target/__mlc_instances.obj.cache",
        "ll/debug/main.ll",
    ];
    for file in kept.iter().chain(&removed) {
        let file = out.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "test").unwrap();
    }
    assert!(clean(root.path(), &[]).status.success());
    for file in kept {
        assert!(out.join(file).is_file(), "{file}");
    }
    for file in removed {
        assert!(!out.join(file).exists(), "{file}");
    }
    assert!(clean(root.path(), &["--all"]).status.success());
    assert!(!out.exists());
    assert!(clean(root.path(), &["--all"]).status.success());
    assert!(!clean(root.path(), &["--all", "-o", "."]).status.success());
}
