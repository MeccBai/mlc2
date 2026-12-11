use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn invoke(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap()
}

fn success(output: Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn formats_one_file_without_resolving_imports_or_loading_project() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("Project.toml"), "invalid [").unwrap();
    let file = root.path().join("main.mml");
    fs::write(&file, "import missing;func main(){var a=1;\n// keep\n}").unwrap();
    fs::write(root.path().join("other.mml"), "broken").unwrap();
    let first = invoke(root.path(), &["fmt", "main.mml"]);
    let summary = String::from_utf8_lossy(&first.stdout);
    assert!(summary.contains("Format completed in "), "{summary}");
    assert!(summary.contains("1 changed, 0 unchanged"), "{summary}");
    assert!(!first.stderr.contains(&b'\r'));
    success(first);
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.contains("    var a = 1;\n    // keep\n"));
    let modified = fs::metadata(&file).unwrap().modified().unwrap();
    let second = invoke(root.path(), &["fmt", "main.mml"]);
    assert!(String::from_utf8_lossy(&second.stdout).contains("0 changed, 1 unchanged"));
    success(second);
    assert_eq!(modified, fs::metadata(&file).unwrap().modified().unwrap());
    assert_eq!(
        fs::read_to_string(root.path().join("other.mml")).unwrap(),
        "broken"
    );
}

#[test]
fn discovers_project_root_and_skips_generated_directories() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("Project.toml"),
        "[Project]\nName='fmt'\nVersion='1'\nOutputDir='output'\nTargets=[]",
    )
    .unwrap();
    fs::create_dir_all(root.path().join("src")).unwrap();
    fs::write(root.path().join("main.mml"), "func main(){}").unwrap();
    fs::write(root.path().join("src/leaf.mml"), "func leaf(){}").unwrap();
    for dir in [
        "build", "target", "objects", "tools", "runtimes", ".git", "output",
    ] {
        fs::create_dir_all(root.path().join(dir)).unwrap();
        fs::write(root.path().join(dir).join("broken.mml"), "broken").unwrap();
    }
    success(invoke(&root.path().join("src"), &["fmt"]));
    assert_eq!(
        fs::read_to_string(root.path().join("main.mml")).unwrap(),
        "func main() {\n}\n"
    );
    assert_eq!(
        fs::read_to_string(root.path().join("src/leaf.mml")).unwrap(),
        "func leaf() {\n}\n"
    );
}

#[test]
fn syntax_error_does_not_modify_any_project_file() {
    let root = tempfile::tempdir().unwrap();
    let original = "func main(){}";
    fs::write(root.path().join("a.mml"), original).unwrap();
    fs::write(root.path().join("z.mml"), "func broken(){var a;}").unwrap();
    let output = invoke(root.path(), &["fmt"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("z.mml"));
    assert_eq!(
        fs::read_to_string(root.path().join("a.mml")).unwrap(),
        original
    );
}

#[test]
fn rejects_missing_file_and_directory_argument() {
    let root = tempfile::tempdir().unwrap();
    assert!(
        !invoke(root.path(), &["fmt", "missing.mml"])
            .status
            .success()
    );
    assert!(!invoke(root.path(), &["fmt", "."]).status.success());
}

#[test]
fn rename_normalizes_project_identifiers_and_is_idempotent() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    fs::write(&path, "unit http_result{pub statusCode:i32;} func ReadResult(inputNumber:i32)->http_result { const limitValue=6; var returnValue=http_result{inputNumber+limitValue};return returnValue;}").unwrap();
    let caller = root.path().join("caller.mml");
    fs::write(&caller, "import main;func run(){main::ReadResult(1);}").unwrap();
    success(invoke(root.path(), &["fmt", "--rename"]));
    let formatted = fs::read_to_string(&path).unwrap();
    for expected in [
        "unit HttpResult",
        "status_code",
        "func read_result(input_number:",
        "const LIMIT_VALUE",
        "var return_value",
    ] {
        assert!(formatted.contains(expected), "{expected}: {formatted}");
    }
    success(invoke(root.path(), &["fmt", "--rename"]));
    assert_eq!(fs::read_to_string(&path).unwrap(), formatted);
    assert!(
        fs::read_to_string(caller)
            .unwrap()
            .contains("main::read_result(1)")
    );
}

#[test]
fn rename_rejects_collisions_before_writing() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("main.mml");
    let original = "func main(){var aName=1;var a_name=2;}";
    fs::write(&path, original).unwrap();
    let output = invoke(root.path(), &["fmt", "--rename"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("same name a_name"));
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
}

#[test]
fn refuses_to_format_library_sources() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("entry.mml");
    let original = "export func ReadValue(){}";
    fs::write(&file, original).unwrap();
    fs::write(root.path().join("Project.toml"), "[Project]\nName='library'\nVersion='1'\nOutputDir='out'\n[[Project.Targets]]\nName='library'\nType='static'").unwrap();
    for args in [&["fmt", "entry.mml"][..], &["fmt", "--rename"][..]] {
        let output = invoke(root.path(), args);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("library"));
    }
    assert_eq!(fs::read_to_string(&file).unwrap(), original);
}
