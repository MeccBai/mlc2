mod support;
use std::{fs, path::Path, process::Command};

fn check(root: &Path, args: &[&str], success: bool) -> serde_json::Value {
    let out = support::run_with_library(
        Command::new(env!("CARGO_BIN_EXE_mlc"))
            .current_dir(root)
            .arg("check")
            .args(args)
            .args([
                "--json",
                "--config",
                "config.toml",
                "--linker",
                "missing-linker",
            ]),
    );
    assert_eq!(out.status.success(), success, "{out:?}");
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["command"], "check");
    assert_eq!(report["artifacts"], serde_json::json!([]));
    report
}

#[test]
fn check_validates_entry_and_live_loans_without_linking() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("config.toml"), "").unwrap();
    let entry = root.join("main.mml");
    for (code, message) in [
        ("func helper() {}", "must define main"),
        (
            "export const func main()->i32{return 1;}",
            "must define main",
        ),
        ("func main(x:i32) {}", "must have no parameters"),
        (
            "func main()->i32 {var a=1;val p=@a;a=2;return $p;}",
            "live borrow",
        ),
    ] {
        fs::write(&entry, code).unwrap();
        let report = check(root, &["main.mml"], false);
        assert!(report.to_string().contains(message), "{report}");
    }
    fs::write(&entry, "func main() {}").unwrap();
    check(root, &["main.mml", "--instant"], true);
    fs::write(&entry, "export func helper() {}").unwrap();
    check(root, &["main.mml", "--type", "static"], true);
}

#[test]
fn check_selects_a_named_target_or_the_whole_project() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("config.toml"), "").unwrap();
    fs::write(
        root.join("Project.toml"),
        r#"
[Project]
Name = "test"
Version = "1.0.0"
OutputDir = "build"
[[Project.Targets]]
Name = "first"
Type = "bin"
Entry = "a.mml"
[[Project.Targets]]
Name = "second"
Type = "bin"
Entry = "b.mml"
"#,
    )
    .unwrap();
    fs::write(root.join("a.mml"), "func main() {}").unwrap();
    fs::write(root.join("b.mml"), "func main() { missing(); }").unwrap();
    check(root, &["first"], true);
    assert!(
        check(root, &[], false)
            .to_string()
            .contains("Unknown function")
    );
    fs::write(root.join("b.mml"), "func main() {}").unwrap();
    check(root, &[], true);
}

#[cfg(windows)]
#[test]
fn checking_an_edit_does_not_validate_the_previous_object() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("config.toml"), "").unwrap();
    let entry = root.join("main.mml");
    for value in [7, 19] {
        fs::write(&entry, format!("func main()->i32 {{return {value};}}")).unwrap();
        check(root, &["main.mml"], true);
        let result = support::run_with_library(
            Command::new(env!("CARGO_BIN_EXE_mlc"))
                .current_dir(root)
                .args(["run", "main.mml", "--config", "config.toml"])
                .arg("--linker")
                .arg(support::linker(root, mlc_manifest::Target::default())),
        );
        assert_eq!(result.status.code(), Some(value), "{result:?}");
    }
}

#[cfg(windows)]
#[test]
fn checking_a_driver_skips_the_host_library_and_bridge_warnings() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("config.toml"), "").unwrap();
    for (path, source) in mlc_examples::project("driver").unwrap().files {
        fs::write(root.join(path), source).unwrap();
    }
    let result = check(root, &["names"], true);
    assert_eq!(result["diagnostics"], serde_json::json!([]));
}

#[test]
fn ctfe_diagnostic_includes_the_failed_calls_output() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("config.toml"), "").unwrap();
    let source = r#"import std;
func main() -> i32 {
    std::println!("Hello, world!",1);
    return 0;
}"#;
    fs::write(root.join("main.mml"), source).unwrap();
    let report = check(root, &["main.mml"], false);
    let error = &report["diagnostics"][0];
    assert_eq!(error["line"], 3, "{report}");
    assert_eq!(
        error["message"], "Format argument count mismatch: expected 0, got 1",
        "{report}"
    );
}

#[test]
fn doc_lint_cross_module() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("config.toml"), "").unwrap();
    fs::write(
        root.join("main.mml"),
        "import lib; func main() { lib::old(); }",
    )
    .unwrap();
    fs::write(
        root.join("lib.mml"),
        r#"doc {unstable:"preview",deprecated:"obsolete",replacement:"Use 'read()' or ‘read_async()’."} export func old() {}"#,
    )
    .unwrap();
    for _ in 0..2 {
        let report = check(root, &["main.mml"], true);
        let messages: Vec<_> = report["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["message"].as_str().unwrap())
            .collect();
        assert!(
            messages.contains(&"Deprecated API: obsolete\n  help: Use 'read()' or ‘read_async()’."),
            "{report}"
        );
        assert!(messages.contains(&"Unstable API: preview"), "{report}");
    }
}

#[test]
fn doc_lint_target_config() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("config.toml"), "").unwrap();
    fs::write(
        root.join("main.mml"),
        r#"doc { deprecated:"old", unstable:"preview" } func f() {} func main(){ f(); }"#,
    )
    .unwrap();
    for (flags, expected) in [
        ("Deprecated = false", Some("Unstable API: preview")),
        ("Unstable = false", Some("Deprecated API: old")),
        ("Deprecated = false\nUnstable = false", None),
    ] {
        fs::write(
            root.join("Project.toml"),
            format!(
                r#"
[Project]
Name = "test"
Version = "1.0.0"
OutputDir = "build"
[[Project.Targets]]
Name = "app"
Type = "bin"
Entry = "main.mml"
[Project.Targets.CheckConfig]
{flags}
"#
            ),
        )
        .unwrap();
        let report = check(root, &["app"], true);
        let items = report["diagnostics"].as_array().unwrap();
        assert_eq!(items.len(), usize::from(expected.is_some()), "{report}");
        if let Some(message) = expected {
            assert_eq!(items[0]["message"], message);
        }
    }
}
