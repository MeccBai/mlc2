#![cfg(windows)]
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn invoke(root: &Path, installation: &Path, args: &[&str]) -> Output {
    fs::write(root.join("config.toml"), "").unwrap();
    Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root)
        .env("MLC", installation)
        .args(args)
        .args(["--config", "config.toml", "--archiver", "llvm-ar"])
        .output()
        .unwrap()
}
fn success(output: Output) {
    assert!(output.status.success(), "{output:?}");
}

fn consume(installation: &Path, name: &str, code: &str, profile: &str) {
    let consumer = tempfile::tempdir().unwrap();
    fs::write(
        consumer.path().join("Project.toml"),
        format!(
            r#"[Project]
Name="consumer"
Version="1.0.0"
[[Project.Targets]]
Name="app"
Type="bin"
Entry="main.mml"
Requires=[{{Name="{name}",Version="1.0.0"}}]
"#
        ),
    )
    .unwrap();
    fs::write(consumer.path().join("main.mml"), code).unwrap();
    let output = invoke(consumer.path(), installation, &["run", "app", profile]);
    assert_eq!(output.status.code(), Some(42), "{output:?}");
}

#[test]
fn source_package_has_no_build_and_only_imported_modules_compile() {
    let project = tempfile::tempdir().unwrap();
    let installation = tempfile::tempdir().unwrap();
    let root = project.path();
    fs::write(
        root.join("Project.toml"),
        r#"[Project]
Name="producer"
Version="1.0.0"
[[Project.Packages]]
Name="lazy"
Source="src"
"#,
    )
    .unwrap();
    fs::create_dir_all(root.join("src/lazy")).unwrap();
    fs::write(
        root.join("src/lazy/good.mml"),
        "export func answer()->i32 {return 42;}",
    )
    .unwrap();
    fs::write(root.join("src/lazy/unused.mml"), "deliberately invalid").unwrap();
    success(invoke(root, installation.path(), &["install", "lazy"]));
    let package = installation.path().join("packages/lazy/1.0.0");
    assert!(package.join("source/lazy/unused.mml").is_file());
    assert!(!package.join("source/.compiled").exists());
    assert!(!root.join("build").exists());
    consume(
        installation.path(),
        "lazy",
        "import lazy::good; func main()->i32{return lazy::good::answer();}",
        "--default",
    );
    assert!(
        !invoke(root, installation.path(), &["install", "lazy"])
            .status
            .success()
    );
}

const PROJECT: &str = r#"[Project]
Name="producer"
Version="1.0.0"
[[Project.Packages]]
Name="network"
Targets=["http","tcp"]
[[Project.Targets]]
Name="http"
Type="static"
[[Project.Targets]]
Name="tcp"
Type="shared"
"#;

#[test]
fn package_targets_install_together_or_not_at_all() {
    let project = tempfile::tempdir().unwrap();
    let installation = tempfile::tempdir().unwrap();
    let root = project.path();
    let installed = installation.path().join("packages/network/1.0.0");
    fs::write(root.join("Project.toml"), PROJECT).unwrap();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(
        root.join("src/http.mml"),
        "export func value()->i32{return 22;}",
    )
    .unwrap();
    fs::write(root.join("src/tcp.mml"), "broken").unwrap();
    let result = invoke(
        root,
        installation.path(),
        &["install", "network", "--release"],
    );
    assert!(!result.status.success());
    assert!(!installed.exists());
    assert!(!installation.path().join("packages/packages.toml").exists());
    fs::write(
        root.join("src/tcp.mml"),
        "export func value()->i32{return 20;}",
    )
    .unwrap();
    success(invoke(
        root,
        installation.path(),
        &["install", "network", "--release"],
    ));
    for target in ["http", "tcp"] {
        assert!(
            installed
                .join(format!("release/{target}/modules/network/{target}.sym"))
                .is_file()
        );
    }
    assert!(!installed.join("source").exists());
    consume(
        installation.path(),
        "network",
        "import network::http; import network::tcp; func main()->i32{return network::http::value()+network::tcp::value();}",
        "--release",
    );
    assert!(
        !invoke(
            root,
            installation.path(),
            &["install", "network", "--release"]
        )
        .status
        .success()
    );
}

#[test]
fn mixed_package_preserves_sources_across_profiles() {
    let project = tempfile::tempdir().unwrap();
    let installation = tempfile::tempdir().unwrap();
    let root = project.path();
    fs::write(
        root.join("Project.toml"),
        PROJECT.replace(
            "Targets=[\"http\",\"tcp\"]",
            "Source=\"src\"\nTargets=[\"http\"]",
        ),
    )
    .unwrap();
    fs::create_dir(root.join("src")).unwrap();
    let source =
        "import network::http; export func answer()->i32{return network::http::value()+2;}";
    fs::write(root.join("src/network.mml"), source).unwrap();
    fs::write(
        root.join("src/http.mml"),
        "export func value()->i32{return 40;}",
    )
    .unwrap();
    success(invoke(
        root,
        installation.path(),
        &["install", "network", "--debug"],
    ));
    fs::write(root.join("src/network.mml"), "modified").unwrap();
    assert!(
        !invoke(
            root,
            installation.path(),
            &["install", "network", "--release"]
        )
        .status
        .success()
    );
    assert!(
        !installation
            .path()
            .join("packages/network/1.0.0/release")
            .exists()
    );
    fs::write(root.join("src/network.mml"), source).unwrap();
    success(invoke(
        root,
        installation.path(),
        &["install", "network", "--release"],
    ));
    for profile in ["--debug", "--release"] {
        consume(
            installation.path(),
            "network",
            "import network; func main()->i32{return network::answer();}",
            profile,
        );
    }
}
