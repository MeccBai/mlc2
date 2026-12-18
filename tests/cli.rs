#![cfg(windows)]
mod support;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

fn mlc(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root)
        .env("MLC", support::library())
        .args(args)
        .output()
        .unwrap()
}

fn success(result: &Output) {
    assert!(
        result.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn shared_jobs_build_six_targets_with_nested_instantiation() {
    for jobs in ["1", "6"] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::write(root.join("config.toml"), "").unwrap();
        let mut project = String::from("[Project]\nName='pool'\nVersion='1'\nOutputDir='build'\n");
        fs::write(
            root.join("dep.mml"),
            "export func<T> id(x:T)->T{return x;} export const func value()->i32{return 7;}",
        )
        .unwrap();
        for i in 0..6 {
            project.push_str(&format!(
                "[[Project.Targets]]\nName='app{i}'\nEntry='app{i}.mml'\nType='bin'\n"
            ));
            fs::write(root.join(format!("app{i}.mml")),
                "import dep; func f()->i32{const x=dep::value();return dep::id<i32>(x);} func main()->i32{return dep::id<i32>(f());}").unwrap();
        }
        fs::write(root.join("Project.toml"), project).unwrap();
        success(&mlc(
            root,
            &["build", "-j", jobs, "--config", "config.toml"],
        ));
        for i in 0..6 {
            let result = Command::new(root.join(format!("build/default/app{i}.exe")))
                .output()
                .unwrap();
            assert_eq!(result.status.code(), Some(7), "{result:?}");
        }
    }
}

#[test]
#[ignore = "Requires sibling lld-link and configured MSVC CRT/SDK libraries"]
fn cli_hello_world_builds_runs_and_reuses_objects() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let output = tempfile::tempdir().unwrap();
    let destination = output.path().to_str().unwrap();
    let args = ["build", "tests/fixtures/hello_world.mml", "-o", destination];
    success(&mlc(&root, &args));
    let executable = output.path().join("default/hello_world.exe");
    let run = Command::new(&executable).output().unwrap();
    success(&run);
    assert_eq!(run.stdout, b"Hello World!\r\n");
    assert!(run.stderr.is_empty());
    let object = output
        .path()
        .join("objects/default")
        .join(mlc_manifest::Target::default().triplet())
        .join("hello_world.obj");
    let before = fs::metadata(&object).unwrap().modified().unwrap();
    success(&mlc(&root, &args));
    assert_eq!(before, fs::metadata(object).unwrap().modified().unwrap());
}

#[test]
#[ignore = "Requires sibling lld-link and configured MSVC CRT/SDK libraries"]
fn project_build_supports_normal_main_globals_imports_and_generics() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("Project.toml"), "[Project]\nName='demo'\nVersion='1'\nOutputDir='build'\n[[Project.Targets]]\nName='app'\nEntry='main.mml'\nType='bin'").unwrap();
    fs::write(
        root.path().join("lib.mml"),
        "export func<T> id(x:T) -> T { return x; }",
    )
    .unwrap();
    fs::write(
        root.path().join("main.mml"),
        "import lib; global val value = 7; func main() -> i32 { return lib::id<i32>(value); }",
    )
    .unwrap();
    success(&mlc(root.path(), &["build", "app"]));
    let run = Command::new(root.path().join("build/default/app.exe"))
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(7), "{run:?}");
    success(&mlc(root.path(), &["build"]));
}

#[test]
#[ignore = "Requires sibling lld-link and configured MSVC CRT/SDK libraries"]
fn cli_library_kinds_and_bad_arguments() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("library.mml"),
        "#[c_abi]# export func answer() -> i32 { return 42; }",
    )
    .unwrap();
    for kind in ["static", "shared"] {
        success(&mlc(root.path(), &["build", "library.mml", "--type", kind]));
    }
    assert!(root.path().join("build/default/library.lib").is_file());
    assert!(root.path().join("build/default/library.dll").is_file());
    assert!(
        !mlc(root.path(), &["build", "library.mml", "--type", "lib"])
            .status
            .success()
    );
    assert!(
        !mlc(root.path(), &["build", "library.mml", "-j", "0"])
            .status
            .success()
    );
    assert!(!mlc(root.path(), &["build", "missing.mml"]).status.success());
    success(&mlc(root.path(), &["--help"]));
}

#[test]
#[ignore = "Requires sibling lld-link and configured MSVC CRT/SDK libraries"]
fn native_linkage_names_are_distinct_between_modules() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("a.mml"),
        "export func value() -> i32 { return 2; }",
    )
    .unwrap();
    fs::write(
        root.path().join("b.mml"),
        "export func value() -> i32 { return 3; }",
    )
    .unwrap();
    fs::write(
        root.path().join("main.mml"),
        "import a; import b; func main() -> i32 { return a::value()+b::value(); }",
    )
    .unwrap();
    success(&mlc(root.path(), &["build", "main.mml"]));
    let run = Command::new(root.path().join("build/default/main.exe"))
        .output()
        .unwrap();
    assert_eq!(run.status.code(), Some(5));
}

#[test]
fn cli_help_and_invalid_output_kind_need_no_linker() {
    let root = tempfile::tempdir().unwrap();
    success(&mlc(root.path(), &["--help"]));
    assert!(
        !mlc(root.path(), &["build", "main.mml", "--type", "lib"])
            .status
            .success()
    );
}

#[test]
fn semantic_error_prints_source_context_instead_of_debug_enum() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("main.mml"),
        "func main() {\r\n    var a = 1;\r\n    return 1;\r\n}\r\n",
    )
    .unwrap();
    let result = mlc(root.path(), &["build", "main.mml"]);
    assert!(!result.status.success());
    let stderr = String::from_utf8(result.stderr).unwrap();
    assert!(stderr.contains("Cannot return a value"), "{stderr}");
    assert!(stderr.trim_end().ends_with("1 error generated."));
    assert!(stderr.contains("main.mml:3:"), "{stderr}");
    assert!(stderr.contains("return 1;"));
    assert!(stderr.contains('^'));
    assert!(!stderr.contains("ErrorHandle"));
    assert!(!stderr.contains("UnexpectedReturnValue"));
    assert!(!stderr.contains(r"\\?\"));
}
