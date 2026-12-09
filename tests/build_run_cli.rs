#![cfg(windows)]
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn invoke(root: &Path, arguments: &[&str]) -> Output {
    fs::write(root.join("config.toml"), "").unwrap();
    Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root)
        .args(arguments)
        .args(["--config", "config.toml"])
        .output()
        .unwrap()
}

#[test]
fn run_requires_a_project_without_explicit_target_and_legacy_entry_is_rejected() {
    let root = tempfile::tempdir().unwrap();
    for args in [vec!["run"], vec!["main.mml"], vec![]] {
        assert!(!invoke(root.path(), &args).status.success());
    }
}

#[test]
fn implicit_run_rejects_projects_without_a_unique_bin() {
    let root = tempfile::tempdir().unwrap();
    let primary = "[Project]\nName='demo'\nVersion='1'\nOutputDir='project-out'\n";
    let target = |name, kind| {
        let entry = if kind == "bin" {
            "Entry='main.mml'\n"
        } else {
            ""
        };
        format!("[[Project.Targets]]\nName='{name}'\n{entry}Type='{kind}'\n")
    };
    for (targets, message) in [
        (target("lib", "static"), "No bin target"),
        (
            target("one", "bin") + &target("two", "bin"),
            "Multiple bin targets: one, two",
        ),
    ] {
        fs::write(
            root.path().join("Project.toml"),
            format!("{primary}{targets}"),
        )
        .unwrap();
        let result = invoke(root.path(), &["run"]);
        assert!(!result.status.success());
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(error.contains(message), "{error}");
    }
}

#[test]
fn standalone_source_ignores_project_and_run_rejects_libraries() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("Project.toml"), "invalid [").unwrap();
    fs::write(root.path().join("main.mml"), "func main(){ return 1; }").unwrap();
    let output = invoke(root.path(), &["build", "main.mml"]);
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("Cannot return a value"), "{error}");
    let output = invoke(root.path(), &["run", "main.mml", "--type", "shared"]);
    assert!(String::from_utf8_lossy(&output.stderr).contains("requires a bin target"));
}

#[test]
#[ignore = "Requires bundled ld.lld.exe and runtime beside the test compiler (MLC installation)"]
fn build_and_run_sources_named_targets_and_all_targets() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("main.mml"),
        "func main()->i32 { return 7; }",
    )
    .unwrap();
    fs::write(
        root.path().join("other.mml"),
        "func main()->i32 { return 0; }",
    )
    .unwrap();
    fs::write(root.path().join("project.toml"), "[Project]\nName='demo'\nVersion='1'\nOutputDir='project-out'\n[[Project.Targets]]\nName='main'\nEntry='main.mml'\nType='bin'\n[[Project.Targets]]\nName='other'\nEntry='other.mml'\nType='bin'\n").unwrap();
    for args in [
        vec!["build", "main.mml"],
        vec!["build", "main"],
        vec!["build"],
    ] {
        let result = invoke(root.path(), &args);
        assert!(result.status.success(), "{result:?}");
    }
    assert!(root.path().join("build/default/main.exe").is_file());
    assert!(root.path().join("project-out/default/main.exe").is_file());
    assert!(root.path().join("project-out/default/other.exe").is_file());
    for target in ["main.mml", "main"] {
        let result = invoke(root.path(), &["run", target]);
        assert_eq!(result.status.code(), Some(7), "{result:?}");
    }
    fs::write(root.path().join("project.toml"), "[Project]\nName='demo'\nVersion='1'\nOutputDir='project-out'\n[[Project.Targets]]\nName='main'\nEntry='main.mml'\nType='bin'\n[[Project.Targets]]\nName='other'\nType='static'\n").unwrap();
    let result = invoke(root.path(), &["run"]);
    assert_eq!(result.status.code(), Some(7), "{result:?}");
    let result = invoke(root.path(), &["run", "missing"]);
    assert!(!result.status.success());
    fs::write(root.path().join("project.toml"), "broken [").unwrap();
    assert_eq!(
        invoke(root.path(), &["run", "main.mml"]).status.code(),
        Some(7)
    );
    // A failed rebuild must not execute the existing program returning 7.
    fs::write(
        root.path().join("main.mml"),
        "func main()->i32 { return missing; }",
    )
    .unwrap();
    let result = invoke(root.path(), &["run", "main.mml"]);
    assert_eq!(result.status.code(), Some(1));
    assert!(!result.stderr.is_empty());
}
