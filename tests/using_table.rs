mod support;
use mlc_builder::artifacts::{self, ObjectMode};
use std::{fs, process::Command};

#[test]
fn reexports_use_flattened_tables_from_prebuilt_dependencies() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let objects = root
        .join("build/objects/default")
        .join(mlc_manifest::Target::default().triplet());
    fs::write(root.join("config.toml"), "").unwrap();
    fs::write(
        root.join("leaf.mml"),
        "export unit Point { pub x:i32; }; export using Base = Point;",
    )
    .unwrap();
    fs::write(
        root.join("mid.mml"),
        "import leaf; using Local = leaf::Base; export using Public = Local;",
    )
    .unwrap();
    fs::write(
        root.join("main.mml"),
        "import mid; using Alias = mid::Public; func main()->i32 { val p = Alias{0}; return p.x; }",
    )
    .unwrap();
    let build = |options: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_mlc"))
            .current_dir(root)
            .env("MLC", support::library())
            .args(["build", "main.mml", "--config", "config.toml"])
            .args(options)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    build(&["--type", "static", "--archiver", "llvm-ar"]);
    for (file, names) in [
        ("leaf", &["Base"][..]),
        ("mid", &["Local", "Public"][..]),
        ("main", &["Alias"][..]),
    ] {
        let path = format!("{file}.sym");
        let mut manifest = artifacts::load(&objects.join(&path)).unwrap().manifest;
        let aliases = &manifest.symbols.summary.using_table;
        for name in names {
            assert_eq!(aliases[&format!("{file}::{name}")], "leaf::Point");
        }
        if file != "main" {
            manifest.config.object = ObjectMode::Only;
            if let Some(obj) = &manifest.config.object_file {
                fs::copy(objects.join(obj), root.join(obj)).unwrap();
            }
            fs::write(root.join(path), artifacts::to_binary(&manifest).unwrap()).unwrap();
            fs::remove_file(root.join(format!("{file}.mml"))).unwrap();
        }
    }
    fs::write(root.join("main.mml"), "import mid; using Other = mid::Public; func main()->i32 { var p:Other = Other{1}; return p.x; }").unwrap();
    build(&[]);
}
