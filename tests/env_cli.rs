mod support;
use std::{fs, process::Command};

#[test]
fn process_arguments() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("main.mml"),
        r#"import std;
import std::env;
func main()->i32 {
    std::println!("{}",std::env::argc());
    std::println!("{}",std::env::arg(1));
    std::println!("{}",std::env::arg(2));
    std::println!("{}",std::env::arg(3));
    val args = std::env::args();
    if args.len() != 5 || str::len(std::env::arg(0)) == 0 {return 1;}
    if !str::eq(std::env::arg(4), "--json") {return 3;}
    if val s:std::String = std::env::get("MLC_TEST_MISSING") {return 4;}
    val key = std::env::get("MLC_TEST_ENV").unwrap();
    std::println!("{}",key);
    val cwd = std::env::current_dir();
    val exe = std::env::current_exe();
    if cwd.is_empty() || exe.is_empty() {return 2;}
    return 0;
}"#,
    )
    .unwrap();
    fs::write(dir.path().join("config.toml"), "").unwrap();
    let out = support::run_with_library(
        Command::new(env!("CARGO_BIN_EXE_mlc"))
            .current_dir(dir.path())
            .env("MLC_TEST_ENV", "值")
            .env_remove("MLC_TEST_MISSING")
            .args([
                "run",
                "main.mml",
                "--config",
                "config.toml",
                "--",
                "你好 world",
                "",
                "--release",
                "--json",
            ]),
    );
    assert!(out.status.success(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stdout)
            .replace("\r", "")
            .contains("5\n你好 world\n\n--release\n值\n"),
        "{out:?}"
    );
}

#[test]
fn env_targets() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("config.toml"), "").unwrap();
    fs::write(
        dir.path().join("main.mml"),
        r#"import std::env;
func main()->i32 {
    val argv = std::env::args();
    val exe = std::env::current_exe();
    val cwd = std::env::current_dir();
    val path = std::env::get("PATH");
    return cast<i32>(std::env::argc()) - 1;
}"#,
    )
    .unwrap();
    for target in [
        "x86_64-pc-windows-msvc",
        "x86_64-pc-windows-gnu",
        "aarch64-pc-windows-msvc",
        "aarch64-pc-windows-gnu",
        "x86_64-unknown-linux-gnu",
        "aarch64-unknown-linux-gnu",
        "x86_64-unknown-linux-musl",
        "aarch64-unknown-linux-musl",
        "x86_64-apple-darwin",
        "aarch64-apple-darwin",
    ] {
        let out = support::run_with_library(
            Command::new(env!("CARGO_BIN_EXE_mlc"))
                .current_dir(dir.path())
                .args([
                    "ll",
                    "main.mml",
                    "--config",
                    "config.toml",
                    "--triplet",
                    target,
                ]),
        );
        assert!(out.status.success(), "{target} {out:?}");
    }
}

#[test]
fn default_bin_and_argument_bounds() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("config.toml"), "").unwrap();
    fs::write(dir.path().join("Project.toml"), "[Project]\nName='demo'\nVersion='1'\nOutputDir='build'\n[[Project.Targets]]\nName='app'\nEntry='main.mml'\nType='bin'\nRequires=[{Name='std',Version='Latest',Type='Source'}]").unwrap();
    fs::write(
        dir.path().join("main.mml"),
        r#"import std::env;
global val count = std::env::argc();
func main()->i32 {
    if count == 1 {return 0;}
    if count == 2 {return cast<i32>(str::len(std::env::arg(1))) - 3;}
    return cast<i32>(str::len(std::env::arg(count)));
}"#,
    )
    .unwrap();
    let run = |args: &[&str]| {
        support::run_with_library(
            Command::new(env!("CARGO_BIN_EXE_mlc"))
                .current_dir(dir.path())
                .args(["run", "--config", "config.toml"])
                .args(args),
        )
    };
    for args in [&[][..], &["--", "abc"]] {
        let out = run(args);
        assert!(out.status.success(), "{out:?}");
    }
    let bad = run(&["--", "abc", "def"]);
    let diagnostic = String::from_utf8_lossy(&bad.stderr);
    assert!(
        !bad.status.success()
            && (diagnostic.contains("Program exited unsuccessfully")
                || diagnostic.contains("Program terminated by signal")),
        "{bad:?}"
    );
}

#[test]
fn process_arguments_are_runtime_only() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("config.toml"), "").unwrap();
    support::write_modules(
        dir.path(),
        r#"import std::env;
export const func count()->u64 {return std::env::argc();}
// main.mml
import provider;
func main()->i32 {const n=provider::count(); return cast<i32>(n);}"#,
    );
    let out = support::run_with_library(
        Command::new(env!("CARGO_BIN_EXE_mlc"))
            .current_dir(dir.path())
            .args(["check", "main.mml", "--config", "config.toml"]),
    );
    assert!(
        !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("CTFE"),
        "{out:?}"
    );
}
