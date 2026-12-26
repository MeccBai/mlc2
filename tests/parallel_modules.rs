use serde_json::Value;
use std::{ffi::OsString, fs, path::Path, process::Command};

fn diamond(left: &str, right: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("config.toml"), "").unwrap();
    fs::write(
        root.join("common.mml"),
        "export func<T> identity(x:T) -> T { return x; }",
    )
    .unwrap();
    for (name, body) in [("left", left), ("right", right)] {
        fs::write(
            root.join(format!("{name}.mml")),
            format!("import common; export func run() -> i32 {{ {body} }}"),
        )
        .unwrap();
    }
    fs::write(
        root.join("main.mml"),
        "import left; import right; func main() -> i32 { return left::run() + right::run(); }",
    )
    .unwrap();
    dir
}

fn emit(root: &Path, jobs: &str, success: bool) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root)
        .args([
            "ll",
            "main.mml",
            "--config",
            "config.toml",
            "--json",
            "-j",
            jobs,
            "-o",
            jobs,
        ])
        .output()
        .unwrap();
    let doc: Value =
        serde_json::from_slice(&output.stdout).unwrap_or_else(|e| panic!("{e}: {output:?}"));
    assert_eq!(output.status.success(), success, "{doc}");
    doc
}

fn modules(root: &Path, jobs: &str) -> Vec<(OsString, String)> {
    let doc = emit(root, jobs, true);
    doc["artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|artifact| {
            let path = Path::new(artifact["path"].as_str().unwrap());
            (
                path.file_name().unwrap().to_owned(),
                fs::read_to_string(path).unwrap(),
            )
        })
        .collect()
}

#[test]
fn sibling_modules_share_one_instance_and_keep_distinct_instances() {
    let dir = diamond(
        r#"common::identity("left"); return common::identity(10);"#,
        "common::identity(true); return common::identity(32);",
    );
    let serial = modules(dir.path(), "1");
    assert_eq!(serial.len(), 5);
    let (_, instances) = serial
        .iter()
        .find(|(name, _)| name == "__mlc_instances.ll")
        .unwrap();
    for ty in ["i32", "bool", "str"] {
        let name = format!("common::identity<{ty}>");
        assert_eq!(
            instances
                .lines()
                .filter(|line| line.starts_with("define ") && line.contains(&name))
                .count(),
            1,
            "{instances}"
        );
    }
    assert_eq!(serial, modules(dir.path(), "4"));
}

#[test]
fn nested_generic_diamond_tracks_body_edits_and_recovers_after_failed_build() {
    let dir = diamond(
        "return common::identity(10);",
        "return common::identity(32);",
    );
    let root = dir.path();
    fs::write(
        root.join("common.mml"),
        "import leaf; export func<T> identity(x:T) -> T { return leaf::pass(x); }",
    )
    .unwrap();
    let write_leaf = |body: &str| {
        fs::write(
            root.join("leaf.mml"),
            format!(
                "export func<T> pass(x:T) -> T {{ {body} }}
                     func<T> pass_again(x:T) -> T {{ return x; }}"
            ),
        )
        .unwrap();
    };
    let compare = || {
        let serial = modules(root, "1");
        assert_eq!(serial, modules(root, "4"));
        let (_, instances) = serial
            .into_iter()
            .find(|(name, _)| name == "__mlc_instances.ll")
            .unwrap();
        for symbol in ["common::identity<i32>", "leaf::pass<i32>"] {
            assert_eq!(
                instances
                    .lines()
                    .filter(|line| line.starts_with("define ") && line.contains(symbol))
                    .count(),
                1,
                "{instances}"
            );
        }
        instances
    };
    write_leaf("return x;");
    let original = compare();
    write_leaf("return pass_again(x);");
    let edited = compare();
    assert_ne!(original, edited);
    assert!(edited.contains("leaf::pass_again<i32>"));

    // The exported signatures remain valid while an ordinary upstream body fails.
    fs::write(
        root.join("leaf.mml"),
        "export func<T> pass(x:T) -> T { return x; }
         export func broken() -> i32 { var v=10; val p=@v; v=1; return $p; }",
    )
    .unwrap();
    let failure = emit(root, "1", false);
    let errors = failure["diagnostics"].as_array().unwrap();
    assert_eq!(errors.len(), 1, "{failure}");
    assert!(errors[0]["file"].as_str().unwrap().ends_with("leaf.mml"));
    assert!(
        errors[0]["message"]
            .as_str()
            .unwrap()
            .contains("live borrow")
    );
    assert_eq!(
        failure["diagnostics"],
        emit(root, "4", false)["diagnostics"]
    );

    write_leaf("return x;");
    assert_eq!(original, compare());
}

#[test]
fn sibling_borrow_errors_follow_import_order() {
    let dir = diamond(
        "var v=common::identity(10); val p=@v; v=1; return $p;",
        "var v=common::identity(32); val p=@v; v=2; return $p;",
    );
    let serial = emit(dir.path(), "1", false);
    let errors = &serial["diagnostics"];
    assert!(
        errors[0]["message"]
            .as_str()
            .unwrap()
            .contains("live borrow")
    );
    assert!(errors[0]["file"].as_str().unwrap().ends_with("left.mml"));
    assert_eq!(errors, &emit(dir.path(), "4", false)["diagnostics"]);
}
