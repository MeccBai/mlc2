use mlc_builder::artifacts;
use std::{fs, path::Path, process::Command};

fn build(root: &Path) -> std::process::Output {
    // The test toolchain is on PATH, not an installed MLC tools/ tree.
    build_with_archiver(root, "llvm-ar")
}

fn build_with_archiver(root: &Path, archiver: &str) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root)
        .args([
            "build",
            "main.mml",
            "--type",
            "static",
            "--archiver",
            archiver,
            "--config",
            "config.toml",
            "-o",
            "out",
        ])
        .output()
        .unwrap()
}

fn run(root: &Path) -> std::process::Output {
    let output = build(root);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

#[test]
fn cli_implementation_change_rebuilds_only_its_object_and_relinks() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("config.toml"), "").unwrap();
    fs::write(
        root.path().join("main.mml"),
        "import leaf; export func entry() -> i32 { return leaf::f(); }",
    )
    .unwrap();
    fs::write(
        root.path().join("leaf.mml"),
        "export func f() -> i32 { return 1; }",
    )
    .unwrap();
    let first = run(root.path());
    let summary = String::from_utf8_lossy(&first.stdout);
    assert!(summary.contains("Build completed in "), "{summary}");
    assert!(summary.contains("Cache hits: 0.0% (0/2)"), "{summary}");
    assert!(!first.stderr.contains(&b'\r'));
    let objects = root
        .path()
        .join("out/objects/default")
        .join(mlc_manifest::Target::default().triplet());
    let main = objects.join("main.obj");
    let leaf = objects.join("leaf.obj");
    let library = root.path().join("out/default/main.lib");
    let main_time = fs::metadata(&main).unwrap().modified().unwrap();
    let leaf_time = fs::metadata(&leaf).unwrap().modified().unwrap();
    let library_time = fs::metadata(&library).unwrap().modified().unwrap();
    let previous = artifacts::load(&objects.join("leaf.sym")).unwrap();
    let second = run(root.path());
    let summary = String::from_utf8_lossy(&second.stdout);
    assert!(summary.contains("Cache hits: 100.0% (2/2)"), "{summary}");
    assert!(summary.contains("links reused: 100.0% (1/1)"), "{summary}");
    assert_eq!(fs::metadata(&main).unwrap().modified().unwrap(), main_time);
    assert_eq!(fs::metadata(&leaf).unwrap().modified().unwrap(), leaf_time);
    assert_eq!(
        fs::metadata(&library).unwrap().modified().unwrap(),
        library_time
    );
    fs::write(
        root.path().join("leaf.mml"),
        "export func f() -> i32 { return 2; }",
    )
    .unwrap();
    run(root.path());
    let current = artifacts::load(&objects.join("leaf.sym")).unwrap();
    assert_eq!(
        previous.manifest.config.symbols_hash,
        current.manifest.config.symbols_hash
    );
    assert_eq!(fs::metadata(&main).unwrap().modified().unwrap(), main_time);
    assert_ne!(fs::metadata(&leaf).unwrap().modified().unwrap(), leaf_time);
    assert_ne!(
        fs::metadata(&library).unwrap().modified().unwrap(),
        library_time
    );
}

#[test]
fn generic_instance_object_is_reused_until_its_ir_changes() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("config.toml"), "").unwrap();
    fs::write(
        root.path().join("main.mml"),
        "func<T> id(x:T) -> T { return x; } export func entry() -> i32 { return id(1); }",
    )
    .unwrap();
    run(root.path());
    let object = root
        .path()
        .join("out/objects/default")
        .join(mlc_manifest::Target::default().triplet())
        .join("__mlc_instances.obj");
    let original = fs::metadata(&object).unwrap().modified().unwrap();
    run(root.path());
    assert_eq!(fs::metadata(&object).unwrap().modified().unwrap(), original);
    fs::write(
        root.path().join("main.mml"),
        "func<T> id(x:T) -> T { val y=x; return y; } export func entry() -> i32 { return id(1); }",
    )
    .unwrap();
    run(root.path());
    assert_ne!(fs::metadata(&object).unwrap().modified().unwrap(), original);
}

#[cfg(windows)]
mod support;

#[cfg(windows)]
#[test]
fn unchanged_objects_reuse_the_link_and_implementation_edits_reach_the_executable() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    fs::write(root.join("config.toml"), "").unwrap();
    fs::write(
        root.join("main.mml"),
        "import middle; func main() -> i32 { return middle::get(); }",
    )
    .unwrap();
    fs::write(
        root.join("middle.mml"),
        "import leaf; export func get() -> i32 { return leaf::get(); }",
    )
    .unwrap();
    let leaf = root.join("leaf.mml");
    let build = || {
        let output = Command::new(env!("CARGO_BIN_EXE_mlc"))
            .current_dir(root)
            .env("MLC", support::library())
            .args(["build", "main.mml", "--config", "config.toml"])
            .output()
            .unwrap();
        let log = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.status.success(), "{log}");
        log
    };
    let run = || {
        Command::new(root.join("build/default/main.exe"))
            .status()
            .unwrap()
            .code()
    };
    let original = "export func get() -> i32 { return 1; }";
    fs::write(&leaf, original).unwrap();
    build();
    assert_eq!(run(), Some(1));
    fs::write(&leaf, original).unwrap();
    // The three source modules share a CGU. The entry wrapper stays independent.
    let warm = build();
    assert!(warm.contains("(4/4)") && warm.contains("(1/1)"), "{warm}");
    fs::write(&leaf, format!("{original}\n// comment only\n")).unwrap();
    let comment = build();
    assert!(
        comment.contains("(1/4)") && comment.contains("(1/1)"),
        "{comment}"
    );
    fs::write(&leaf, "export func get() -> i32 { return 2; }").unwrap();
    let edited = build();
    assert!(
        edited.contains("(1/4)") && edited.contains("(0/1)"),
        "{edited}"
    );
    assert_eq!(run(), Some(2));
}

#[test]
fn dependency_index_trusts_intermediates_and_recovers_missing_final_output() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    fs::write(root.join("config.toml"), "").unwrap();
    fs::write(
        root.join("main.mml"),
        "import leaf; export func entry() -> i32 { return leaf::f(); }",
    )
    .unwrap();
    fs::write(
        root.join("leaf.mml"),
        "export func f() -> i32 { return 1; }",
    )
    .unwrap();
    run(root);
    let out = root.join("out");
    let deps = out.join(mlc_manifest::DEPS_FILE);
    let bytes = fs::read(&deps).unwrap();
    assert_eq!(&bytes[..8], b"MLCDEPS1");
    let index: serde_json::Value = rmp_serde::from_slice(&bytes[12..]).unwrap();
    let snapshot = index["targets"]
        .as_object()
        .unwrap()
        .values()
        .next()
        .unwrap();
    let nodes = snapshot["modules"].as_array().unwrap();
    let leaf_id = nodes[0]["imports"]["leaf"].as_u64().unwrap() as usize;
    assert_eq!(nodes[leaf_id]["name"], "leaf");
    for key in ["source", "interface", "object"] {
        assert_eq!(nodes[leaf_id][key].as_str().unwrap().len(), 64);
    }

    let syntax = out.join(".syntax");
    fs::rename(&syntax, out.join("unused-syntax")).unwrap();
    run(root);
    assert!(!syntax.exists(), "a complete hit must not parse the source");
    assert_eq!(fs::read(&deps).unwrap(), bytes);

    // Touch without changing bytes. Refresh the stamp but keep bypassing parsing.
    let leaf = root.join("leaf.mml");
    let previous = fs::metadata(&leaf).unwrap().modified().unwrap();
    fs::File::options()
        .write(true)
        .open(&leaf)
        .unwrap()
        .set_modified(previous - std::time::Duration::from_secs(30))
        .unwrap();
    run(root);
    let refreshed = fs::read(&deps).unwrap();
    assert_ne!(refreshed, bytes);
    assert!(!syntax.exists());
    run(root);
    assert_eq!(fs::read(&deps).unwrap(), refreshed);
    assert!(!syntax.exists());

    let obj = out
        .join("objects/default")
        .join(mlc_manifest::Target::default().triplet())
        .join("leaf.obj");
    let symbol = obj.with_extension(mlc_manifest::SYMBOL_EXTENSION);
    let docs = obj.with_extension(mlc_manifest::DOC_EXTENSION);
    fs::remove_file(&obj).unwrap();
    fs::remove_file(&symbol).unwrap();
    fs::write(&docs, "untracked").unwrap();
    run(root);
    assert_eq!(fs::read(&deps).unwrap(), refreshed);
    assert!(!obj.exists() && !symbol.exists() && !syntax.exists());
    assert_eq!(fs::read_to_string(&docs).unwrap(), "untracked");

    fs::remove_file(out.join("default/main.lib")).unwrap();
    run(root);
    assert!(obj.is_file() && symbol.is_file());
    assert!(!docs.exists());
    assert!(syntax.exists());
    fs::write(
        root.join("leaf.mml"),
        "export func f() -> i32 { return 7; }",
    )
    .unwrap();
    run(root);
    assert_ne!(fs::read(&deps).unwrap(), bytes);
}

#[cfg(windows)]
#[test]
fn ctfe_tracks_only_the_defining_modules_import_closure() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    fs::write(root.join("config.toml"), "").unwrap();
    fs::write(
        root.join("main.mml"),
        "import math; import other; func main()->i32 { const x = math::answer(); return x; }",
    )
    .unwrap();
    fs::write(
        root.join("math.mml"),
        "import helper; export const func answer()->i32 { return helper::get(); }",
    )
    .unwrap();
    let helper = root.join("helper.mml");
    let other = root.join("other.mml");
    fs::write(&helper, "export func get()->i32 { return 17; }").unwrap();
    fs::write(&other, "export func f()->i32 { return 1; }").unwrap();

    let build = |expected| {
        let result = Command::new(env!("CARGO_BIN_EXE_mlc"))
            .current_dir(root)
            .env("MLC", support::library())
            .env("MLC_TIMINGS", "1")
            .args(["build", "main.mml", "--config", "config.toml"])
            .output()
            .unwrap();
        let log = String::from_utf8(result.stderr).unwrap();
        assert!(result.status.success(), "{log}");
        assert_eq!(
            Command::new(root.join("build/default/main.exe"))
                .status()
                .unwrap()
                .code(),
            Some(expected)
        );
        log
    };

    assert!(build(17).contains("ctfe.miss"));
    fs::write(&other, "export func f()->i32 { return 2; }").unwrap();
    let unrelated = build(17);
    assert!(!unrelated.contains("ctfe.fingerprint"), "{unrelated}");
    // Re-analyzing the caller still hits the on-disk cache after an unrelated edit.
    fs::write(
        root.join("main.mml"),
        "import math; import other; func main()->i32 { const x = math::answer(); return x+0; }",
    )
    .unwrap();
    let caller = build(17);
    assert!(caller.contains("ctfe.hit"), "{caller}");
    fs::write(&other, "export func f()->i32 { return 3; }").unwrap();
    assert!(!build(17).contains("ctfe.fingerprint"));
    fs::write(&helper, "export func get()->i32 { return 23; }").unwrap();
    let changed = build(23);
    assert!(changed.contains("ctfe.miss"), "{changed}");
}

#[test]
fn dependency_edits_prune_removed_modules_and_reject_cycles_before_commit() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    fs::write(root.join("config.toml"), "").unwrap();
    let entry = root.join("main.mml");
    let old = root.join("old.mml");
    let new = root.join("next.mml");
    fs::write(
        &entry,
        "import old; export func entry()->i32 {return old::f();}",
    )
    .unwrap();
    fs::write(&old, "export func f()->i32 {return 1;}").unwrap();
    run(root);
    fs::remove_file(old).unwrap();
    fs::write(&new, "export func f()->i32 {return 2;}").unwrap();
    fs::write(
        &entry,
        "import next; export func entry()->i32 {return next::f();}",
    )
    .unwrap();
    run(root);
    let deps = root.join("out").join(mlc_manifest::DEPS_FILE);
    let good = fs::read(&deps).unwrap();
    let index: serde_json::Value = rmp_serde::from_slice(&good[12..]).unwrap();
    let target = index["targets"]
        .as_object()
        .unwrap()
        .values()
        .next()
        .unwrap();
    let nodes = target["modules"].as_array().unwrap();
    assert_eq!(nodes.len(), 2);
    assert_eq!(nodes[1]["name"], "next");
    fs::write(&new, "import main; export func f()->i32 {return 2;}").unwrap();
    let failure = build(root);
    assert!(!failure.status.success());
    let log = String::from_utf8_lossy(&failure.stderr);
    assert!(log.contains("Import cycle"), "{log}");
    assert_eq!(fs::read(&deps).unwrap(), good);
    fs::write(&new, "export func f()->i32 {return 3;}").unwrap();
    run(root);
}

#[test]
fn failed_link_discards_prepared_dependency_snapshot() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    fs::write(root.join("config.toml"), "").unwrap();
    let source = root.join("main.mml");
    fs::write(&source, "export func entry() -> i32 { return 1; }").unwrap();
    run(root);
    let index = root.join("out").join(mlc_manifest::DEPS_FILE);
    let previous = fs::read(&index).unwrap();

    fs::write(&source, "export func entry() -> i32 { return 200; }").unwrap();
    // A missing tool disables dependency caching. This executable exists but
    // rejects llvm-ar's "rcs" arguments, so preparation runs alongside the failure.
    let failure = build_with_archiver(root, env!("CARGO_BIN_EXE_mlc"));
    assert!(!failure.status.success());
    let log = String::from_utf8_lossy(&failure.stderr);
    assert!(log.contains("Link failed ("), "{log}");
    assert_eq!(fs::read(&index).unwrap(), previous);

    run(root);
    assert_ne!(fs::read(&index).unwrap(), previous);
    let next = run(root);
    assert!(String::from_utf8_lossy(&next.stdout).contains("links reused: 100.0% (1/1)"));
}

#[test]
fn damaged_dependency_index_is_rebuilt() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    fs::write(root.join("config.toml"), "").unwrap();
    fs::write(root.join("main.mml"), "export func entry() -> i32 { return 3; }").unwrap();
    run(root);
    let deps = root.join("out").join(mlc_manifest::DEPS_FILE);
    let valid = fs::read(&deps).unwrap();
    let mut malformed = valid[..12].to_vec();
    malformed.push(0xc1);
    for bytes in [b"damaged".as_slice(), b"MLCDEPS1", malformed.as_slice()] {
        fs::write(&deps, bytes).unwrap();
        run(root);
        let rebuilt = fs::read(&deps).unwrap();
        assert!(rebuilt.starts_with(b"MLCDEPS1") && rebuilt.len() > 12);
    }
}

#[test]
fn higher_priority_imports_rebind_cached_dependencies() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let library = |name: &str| {
        root.join(name)
            .join(mlc_manifest::Target::default().triplet())
    };
    for path in ["a", "b"] {
        fs::create_dir_all(library(path)).unwrap();
    }
    fs::write(root.join("config.toml"), r#"LibDirs = ["a", "b"]"#).unwrap();
    fs::write(
        root.join("main.mml"),
        "import leaf; export func entry()->i32 {return leaf::f();}",
    )
    .unwrap();
    fs::write(
        library("b").join("leaf.mml"),
        "export func f()->i32 {return 1;}",
    )
    .unwrap();
    run(root);
    let selected = || {
        let bytes = fs::read(root.join("out").join(mlc_manifest::DEPS_FILE)).unwrap();
        let index: serde_json::Value = rmp_serde::from_slice(&bytes[12..]).unwrap();
        let target = index["targets"]
            .as_object()
            .unwrap()
            .values()
            .next()
            .unwrap();
        std::path::PathBuf::from(target["modules"][1]["file"].as_str().unwrap())
    };
    assert!(selected() == library("b").join("leaf.mml").canonicalize().unwrap());
    fs::write(
        library("a").join("leaf.mml"),
        "export func f()->i32 {return 2;}",
    )
    .unwrap();
    run(root);
    assert!(selected() == library("a").join("leaf.mml").canonicalize().unwrap());
    fs::write(root.join("leaf.mml"), "export func f()->i32 {return 3;}").unwrap();
    run(root);
    assert_eq!(selected(), root.join("leaf.mml").canonicalize().unwrap());
    fs::remove_file(root.join("leaf.mml")).unwrap();
    run(root);
    assert!(selected() == library("a").join("leaf.mml").canonicalize().unwrap());
    let universal = root.join("a/universal/leaf.mml");
    fs::create_dir_all(universal.parent().unwrap()).unwrap();
    fs::write(&universal, "export func f()->i32 {return 4;}").unwrap();
    fs::remove_file(library("a").join("leaf.mml")).unwrap();
    run(root);
    assert_eq!(selected(), library("b").join("leaf.mml").canonicalize().unwrap());
    fs::remove_file(library("b").join("leaf.mml")).unwrap();
    run(root);
    assert_eq!(selected(), universal.canonicalize().unwrap());
    fs::write(library("b").join("leaf.mml"), "export func f()->i32 {return 5;}").unwrap();
    run(root);
    assert_eq!(selected(), library("b").join("leaf.mml").canonicalize().unwrap());
}

#[cfg(windows)]
#[test]
fn instant_ignores_snapshots_and_does_not_certify_a_replaced_executable() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    fs::write(root.join("config.toml"), "").unwrap();
    fs::write(root.join("main.mml"), "import leaf; func main()->i32 {return leaf::get();}").unwrap();
    let build = |instant: bool, value: i32| {
        fs::write(root.join("leaf.mml"), format!("export func get()->i32 {{return {value};}}")).unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mlc"));
        cmd.current_dir(root)
            .env("MLC", support::library())
            .args(["build", "main.mml", "--config", "config.toml"]);
        if instant {
            cmd.arg("--instant");
        }
        let result = cmd.output().unwrap();
        assert!(result.status.success(), "{result:?}");
        assert_eq!(Command::new(root.join("build/default/main.exe")).status().unwrap().code(), Some(value));
    };
    build(true, 1);
    let deps = root.join("build").join(mlc_manifest::DEPS_FILE);
    assert!(!deps.exists());
    assert!(!root.join("build/objects").exists());
    build(false, 2);
    let snapshot = fs::read(&deps).unwrap();
    build(true, 3);
    assert_eq!(fs::read(&deps).unwrap(), snapshot);
    build(false, 2);
}
