//! The router and formatter must work without the compiler worker or LLVM DLL.
use std::{fs, path::Path, process::Command};

fn router(root: &Path) -> std::path::PathBuf {
    let path = root.join(format!("mlc{}", std::env::consts::EXE_SUFFIX));
    fs::copy(env!("CARGO_BIN_EXE_mlc"), &path).unwrap();
    path
}

#[test]
fn version_and_help_do_not_require_workers() {
    let root = tempfile::tempdir().unwrap();
    let executable = router(root.path());
    for flag in ["--version", "--help"] {
        let result = Command::new(&executable)
            .current_dir(root.path())
            .env("PATH", "")
            .arg(flag)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
    }
    let result = Command::new(&executable)
        .current_dir(root.path())
        .args(["build", "missing.mml"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("Command worker not found"));
}

#[test]
fn formatting_works_without_llvm_or_compiler_worker() {
    let root = tempfile::tempdir().unwrap();
    let executable = router(root.path());
    fs::copy(
        env!("CARGO_BIN_EXE_mlc-fmt"),
        root.path()
            .join(format!("mlc-fmt{}", std::env::consts::EXE_SUFFIX)),
    )
    .unwrap();
    let source = root.path().join("main.mml");
    fs::write(&source, "func main(){}").unwrap();
    let result = Command::new(&executable)
        .current_dir(root.path())
        .env("PATH", "")
        .args(["fmt", "main.mml"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert_eq!(fs::read_to_string(source).unwrap(), "func main() {\n}\n");
}

#[test]
fn example_worker_exports_without_llvm_and_never_overwrites() {
    let root = tempfile::tempdir().unwrap();
    let executable = router(root.path());
    fs::copy(
        env!("CARGO_BIN_EXE_mlc-example"),
        root.path()
            .join(format!("mlc-example{}", std::env::consts::EXE_SUFFIX)),
    )
    .unwrap();
    let example = |args: &[&str]| {
        Command::new(&executable)
            .current_dir(root.path())
            .env("PATH", "")
            .arg("example")
            .args(args)
            .output()
            .unwrap()
    };
    let list = example(&[]);
    assert!(list.status.success(), "{list:?}");
    assert_eq!(
        list.stdout,
        mlc_examples::render("list").unwrap().as_bytes()
    );
    let create = example(&["unions", "-o", "unions"]);
    assert!(create.status.success(), "{create:?}");
    let entry = root.path().join("unions/src/main.mml");
    assert!(
        fs::read_to_string(&entry)
            .unwrap()
            .contains("union<T> Result")
    );
    assert!(root.path().join("unions/Project.toml").is_file());
    fs::write(&entry, "local edits").unwrap();
    let retry = example(&["driver", "-o", "unions"]);
    assert!(!retry.status.success());
    assert_eq!(fs::read_to_string(&entry).unwrap(), "local edits");
    assert!(!example(&["missing", "-o", "unused"]).status.success());
    assert!(!root.path().join("unused").exists());
    let firmware = example(&["embedded", "-o", "firmware"]);
    assert!(firmware.status.success(), "{firmware:?}");
    for file in ["Project.toml", "Board.toml", "src/main.mml"] {
        let generated = fs::read_to_string(root.path().join("firmware").join(file)).unwrap();
        assert_eq!(
            generated,
            mlc_examples::render(&format!("embedded/{file}")).unwrap()
        );
    }
    let multi = example(&["driver", "-o", "nested/demo"]);
    assert!(multi.status.success(), "{multi:?}");
    for name in ["Project.toml", "main.mml", "names.mml"] {
        assert_eq!(
            fs::read_to_string(root.path().join("nested/demo").join(name)).unwrap(),
            mlc_examples::render(&format!("driver/{name}")).unwrap()
        );
    }
}
