mod support;
use std::{fs, process::Command};

#[test]
fn worker_reports_the_file_and_stage_before_exhausting_the_stack() {
    for (name, phase, source) in [
        (
            "deep.mml",
            "syntax parsing",
            format!("func main()->i32{{return {}1{};}}", "(".repeat(5000), ")".repeat(5000)),
        ),
        (
            "expand.mml",
            "generic instantiation",
            "unit<T> Wrap { pub x:T; }; func<T> expand(x:T){expand(Wrap<T>{x});} func main(){expand(1);}".into(),
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(name), source).unwrap();
        fs::write(dir.path().join("config.toml"), "").unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_mlc"))
            .current_dir(dir.path())
            .env("MLC", support::library())
            .args(["build", name, "--config", "config.toml", "--json"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let message = report["diagnostics"][0]["message"].as_str().unwrap();
        assert!(message.contains(name) && message.contains(phase) && message.contains("too complex"), "{message}");
    }
}
