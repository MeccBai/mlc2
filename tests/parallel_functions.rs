mod support;

use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn emit(root: &Path, jobs: &str, flags: &[&str], success: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root)
        .env("MLC", support::library())
        .args(["ll", "main.mml", "--json", "-j", jobs, "-o", jobs])
        .args(flags)
        .output()
        .unwrap();
    let doc: Value =
        serde_json::from_slice(&output.stdout).unwrap_or_else(|e| panic!("{e}: {output:?}"));
    assert_eq!(output.status.success(), success, "{doc}");
    doc
}

#[test]
fn function_and_instance_ir_are_independent_of_worker_count() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("main.mml"),
        r#"func<T> identity(x:T) -> T { return x; }
unit Box { pub value:i32; }
impl Box {
    pub func read($self) -> i32 { return identity(self->value); }
}
func left() -> str { return "shared"; }
func right() -> str { return "shared"; }
func other() -> str { return "other"; }
func main() -> i32 {
    val b = Box { 7 };
    right(); other(); identity(left());
    return b.read();
}"#,
    )
    .unwrap();

    for flags in [&[] as &[&str], &["--debug"]] {
        let modules = |jobs| {
            let doc = emit(root, jobs, flags, true);
            let read = |file: &str| {
                let path = doc["artifacts"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|a| a["path"].as_str().map(Path::new))
                    .find(|path| path.ends_with(file))
                    .unwrap_or_else(|| panic!("missing {file}: {doc}"));
                fs::read_to_string(path).unwrap()
            };
            (read("main.ll"), read("__mlc_instances.ll"))
        };
        let serial = modules("1");
        assert!(serial.0.contains("Box::read"));
        assert!(serial.1.contains("identity<i32>") && serial.1.contains("identity<str>"));
        assert_eq!(serial, modules("4"));
    }
}

#[test]
fn safety_errors_and_instance_notes_are_independent_of_worker_count() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("main.mml"),
        r#"resource Token:i32 { null=-1; deconstruct=close(self); }
func close(n:i32) {}
func<T> duplicate(x:T) { val a=x; val b=x; }
func first() { val t:res<Token> = 1; duplicate(t); }
func second() { val t:res<Token> = 2; duplicate(t); }
func last() { val t:res<Token> = 3; val a=t; val b=t; }
func main() { first(); second(); last(); }"#,
    )
    .unwrap();
    let serial = emit(dir.path(), "1", &[], false);
    let errors = &serial["diagnostics"];
    assert_eq!(errors.as_array().unwrap().len(), 2, "{serial}");
    for error in errors.as_array().unwrap() {
        assert_eq!(error["severity"], "error");
        assert!(
            error["message"].as_str().unwrap().contains("moved"),
            "{serial}"
        );
    }
    assert_eq!(errors[0]["line"], 4);
    assert_eq!(errors[0]["relatedInformation"].as_array().unwrap().len(), 2);
    assert_eq!(errors[1]["line"], 6);
    assert_eq!(errors, &emit(dir.path(), "4", &[], false)["diagnostics"]);
}
