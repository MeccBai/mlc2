use std::process::Command;

#[test]
fn example_commands_need_no_project_or_config_and_print_only_text() {
    let root = tempfile::tempdir().unwrap();
    let invalid_config = root.path().join("config.toml");
    std::fs::write(&invalid_config, "not valid toml [[[!").unwrap();
    let run = |name: &str| {
        Command::new(env!("CARGO_BIN_EXE_mlc"))
            .current_dir(root.path())
            .args(["example", name, "--config"])
            .arg(&invalid_config)
            .output()
            .unwrap()
    };
    let listing = run("list");
    assert!(
        listing.status.success(),
        "{}",
        String::from_utf8_lossy(&listing.stderr)
    );
    assert!(listing.stderr.is_empty());
    assert_eq!(
        String::from_utf8(listing.stdout).unwrap(),
        mlc_examples::render("list").unwrap()
    );
    for example in mlc_examples::EXAMPLES {
        let output = run(example.name);
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        assert_eq!(output.stdout, example.source.as_bytes());
    }
    let unknown = run("unknown");
    assert!(!unknown.status.success());
    assert!(unknown.stdout.is_empty());
    assert!(
        String::from_utf8(unknown.stderr)
            .unwrap()
            .contains("mlc example list")
    );
    assert!(!root.path().join("build").exists());
}

#[cfg(windows)]
mod support;

// The example projects share one temporary installation and its writable std cache.
#[cfg(windows)]
static EXAMPLE_BUILD: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(windows)]
#[test]
fn multi_module_project_generates_and_runs() {
    let _guard = EXAMPLE_BUILD.lock().unwrap_or_else(|e| e.into_inner());
    let root = tempfile::tempdir().unwrap();
    let mlc = env!("CARGO_BIN_EXE_mlc");
    let generated = Command::new(mlc)
        .current_dir(root.path())
        .args(["example", "multi-module", "-o", "weather"])
        .output()
        .unwrap();
    assert!(generated.status.success(), "{generated:?}");
    let project = root.path().join("weather");
    for (file, source) in mlc_examples::project("multi-module").unwrap().files {
        assert_eq!(std::fs::read_to_string(project.join(file)).unwrap(), source);
    }
    std::fs::write(project.join("config.toml"), "").unwrap();
    let result = Command::new(mlc)
        .env("MLC", support::library())
        .current_dir(project)
        .args(["run", "--config", "config.toml"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let stdout = String::from_utf8_lossy(&result.stdout);
    assert!(
        stdout.lines().any(|line| line == "Harbor: 24 C"),
        "{stdout}"
    );
}

#[cfg(windows)]
#[test]
fn bundled_driver_derives_names_again_after_an_enum_edit() {
    let _guard = EXAMPLE_BUILD.lock().unwrap_or_else(|e| e.into_inner());
    let root = tempfile::tempdir().unwrap();
    let project = root.path();
    for file in ["Project.toml", "names.mml", "main.mml"] {
        let output = Command::new(env!("CARGO_BIN_EXE_mlc"))
            .current_dir(project)
            .args(["example", &format!("driver/{file}")])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        std::fs::write(project.join(file), output.stdout).unwrap();
    }
    std::fs::write(project.join("config.toml"), "").unwrap();
    let check = |expected: &str| {
        let result = Command::new(env!("CARGO_BIN_EXE_mlc"))
            .env("MLC", support::library())
            .current_dir(project)
            .args(["run", "app", "--config", "config.toml"])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let stdout = String::from_utf8_lossy(&result.stdout);
        assert!(stdout.lines().any(|line| line == expected), "{stdout}");
    };
    check("Idle -> Running -> Done");
    let main = project.join("main.mml");
    let source = std::fs::read_to_string(&main)
        .unwrap()
        .replace("Done(42)", "Paused(20), Done(42)")
        .replace("state_name(State::Running)", "state_name(State::Paused)");
    std::fs::write(main, source).unwrap();
    check("Idle -> Paused -> Done");
}

#[cfg(windows)]
#[test]
fn specialization_project_generates_and_runs() {
    run_example("specialization", "Fixed: 175, Percent: 170");
}

#[cfg(windows)]
#[test]
fn if_variant_project_generates_and_runs() {
    run_example("if-variant", "borrowed=41\nlocal=42");
}

#[cfg(windows)]
fn run_example(name: &str, expected: &str) {
    let _guard = EXAMPLE_BUILD.lock().unwrap_or_else(|e| e.into_inner());
    let root = tempfile::tempdir().unwrap();
    let mlc = env!("CARGO_BIN_EXE_mlc");
    let generated = Command::new(mlc)
        .current_dir(root.path())
        .args(["example", name, "-o", name])
        .output()
        .unwrap();
    assert!(generated.status.success(), "{generated:?}");
    let project = root.path().join(name);
    std::fs::write(project.join("config.toml"), "").unwrap();
    let result = Command::new(mlc)
        .env("MLC", support::library())
        .current_dir(project)
        .args(["run", "--config", "config.toml"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert!(
        String::from_utf8_lossy(&result.stdout)
            .replace("\r\n", "\n")
            .contains(expected),
        "{result:?}"
    );
}
