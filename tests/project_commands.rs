mod support;
use mlc_builder::{artifacts, project::ProjectFile};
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
fn success(result: Output) -> Output {
    assert!(
        result.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    result
}

#[test]
fn driver_target_cannot_fall_through_to_a_native_build() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("Project.toml"),
        r#"
[Project]
Name = "test"
Version = "1.0.0"
OutputDir = "build"
Triplet = "cross-target"
[[Project.Targets]]
Name = "derive"
Type = "driver"
Entry = "entry.mml"
"#,
    )
    .unwrap();
    fs::write(
        root.path().join("entry.mml"),
        "export attribute rename; export driver func generate()->Code<Module> { return result; }",
    )
    .unwrap();
    let check = |args: &[&str], diagnostic: &str| {
        let result = Command::new(env!("CARGO_BIN_EXE_mlc"))
            .current_dir(root.path())
            .env("MLC", support::library())
            .args(args)
            .output()
            .unwrap();
        assert!(!result.status.success());
        assert!(
            String::from_utf8_lossy(&result.stderr).contains(diagnostic),
            "{result:?}"
        );
    };
    check(&["build", "derive", "--type", "bin"], "Cannot override");
    check(
        &["ll", "entry.mml"],
        "only allowed in a driver target Entry",
    );
    fs::write(root.path().join("entry.mml"), "func main() {}").unwrap();
    check(&["build", "derive"], "exactly one exported driver function");
    assert!(!root.path().join("build/release").exists());
}

#[cfg(windows)]
#[test]
fn driver_reflects_and_injects_before_compilation() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("config.toml"), "").unwrap();
    fs::write(
        root.join("Project.toml"),
        r#"
[Project]
Name="demo"
Version="1.0.0"
OutputDir="build"
[[Project.Targets]]
Name="app"
Entry="app.mml"
Type="bin"
[[Project.Targets.Requires]]
Name="logos"
Type="Driver"
Version="1.0.0"
[[Project.Targets]]
Name="logos"
Entry="generator.mml"
Type="driver"
Requires = [{ Name="std", Version="Latest", Type="Source" }]
"#,
    )
    .unwrap();
    fs::write(
        root.join("app.mml"),
        r#"
import logos;
import std::meta;
enum Token(i32) { #[logos::regex("abc")]# Word(0) }
inject logos::generate#(std::meta::code_of(Token));
func main()->i32 { return generated(); }
"#,
    )
    .unwrap();
    let write_driver = |source: &str| {
        let template = r#"
import std::base;
import std::reflection;
export attribute regex;
export driver func generate(input: std::reflection::Enum) -> std::reflection::Code<std::reflection::Module> {
    if (input.variants.at(0)->attributes.at(0)->args.len() != 5) {
        return std::reflection::Code<std::reflection::Module>{std::base::String::from("func generated()->i32 { return 99; }")};
    }
    return std::reflection::Code<std::reflection::Module>{std::base::String::from("SOURCE")};
}

"#;
        fs::write(
            root.join("generator.mml"),
            template.replace("SOURCE", source),
        )
        .unwrap();
    };
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_mlc"))
            .current_dir(root)
            .env("MLC", support::library())
            .args(["run", "app", "--config", "config.toml"])
            .output()
            .unwrap()
    };
    write_driver("func generated()->i32 { return 0; }");
    success(run());
    success(run());
    write_driver("func generated()->i32 { return 42; }");
    let result = run();
    assert_eq!(result.status.code(), Some(42), "{result:?}");
    for source in [
        "import std; func generated()->i32 { return 0; }",
        "func generated(",
    ] {
        write_driver(source);
        let result = run();
        assert!(!result.status.success(), "{result:?}");
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(
            error.contains("app.mml") && error.contains("inject"),
            "{error}"
        );
    }
}

#[test]
fn driver_dependency_cycles_fail_before_running_any_provider() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut manifest = String::from("[Project]\nName='demo'\nVersion='1.0.0'\nOutputDir='build'\n");
    for (name, dependency) in [("first", "second"), ("second", "first")] {
        manifest.push_str(&format!(
            "[[Project.Targets]]\nName='{name}'\nEntry='{name}.mml'\nType='driver'\n\
             [[Project.Targets.Requires]]\nName='{dependency}'\nVersion='1.0.0'\nType='Driver'\n"
        ));
        fs::write(root.join(format!("{name}.mml")), "").unwrap();
    }
    fs::write(root.join("Project.toml"), manifest).unwrap();
    fs::write(root.join("config.toml"), "").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root)
        .env("MLC", root)
        .args(["build", "first", "--config", "config.toml"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("Driver dependency cycle"), "{error}");
}

#[test]
fn init_creates_a_valid_project_and_never_overwrites_existing_files() {
    let root = tempfile::tempdir().unwrap();
    success(invoke(root.path(), &["init", "demo"]));
    let project = root.path().join("demo");
    let config = ProjectFile::load(&project).unwrap().unwrap();
    assert_eq!(config.project.name, "demo");
    assert_eq!(
        config.project.targets[0].requires,
        mlc_builder::packages::default_requirements()
    );
    assert_eq!(config.project.targets[0].entry, Path::new("src/main.mml"));
    assert_eq!(
        config.project.targets[0].profile,
        Some(mlc_builder::project::BuildMode::Default)
    );
    let source = project.join("src/main.mml");
    let original = fs::read(&source).unwrap();
    let template = std::str::from_utf8(&original).unwrap();
    assert_eq!(mlc_formatter::format(template).unwrap(), template);
    assert!(!invoke(root.path(), &["init", "demo"]).status.success());
    assert_eq!(fs::read(&source).unwrap(), original);
    fs::write(project.join("config.toml"), "").unwrap();
    success(
        Command::new(env!("CARGO_BIN_EXE_mlc"))
            .current_dir(&project)
            .args(["ll", "src/main.mml", "--config", "config.toml"])
            .env("MLC", support::library())
            .output()
            .unwrap(),
    );
    // Project names are TOML-escaped rather than interpolated into configuration text.
    success(invoke(root.path(), &["init", "项目-one"]));
    assert_eq!(
        ProjectFile::load(&root.path().join("项目-one"))
            .unwrap()
            .unwrap()
            .project
            .name,
        "项目-one"
    );
}

#[test]
fn missing_inputs_and_imports_report_expected_absolute_paths() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("config.toml"), "").unwrap();
    for args in [
        vec!["ll", "missing.mml", "--config", "config.toml"],
        vec!["symbols", "missing.h"],
        vec!["build"],
        vec!["ll", "main.mml", "--config", "missing-config.toml"],
    ] {
        let result = invoke(root.path(), &args);
        assert!(!result.status.success());
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(error.contains("Expected path"), "{error}");
        assert!(error.contains(root.path().to_str().unwrap()), "{error}");
    }
    fs::write(
        root.path().join("main.mml"),
        "import absent::leaf;func main(){}",
    )
    .unwrap();
    let result = invoke(
        root.path(),
        &[
            "ll",
            "main.mml",
            "--config",
            "config.toml",
            "--lib-dir",
            "lib",
        ],
    );
    let error = String::from_utf8_lossy(&result.stderr).replace('\\', "/");
    assert!(!result.status.success());
    assert!(
        error.lines().any(|line| {
            let path = line.trim();
            std::path::Path::new(path).is_absolute()
                && path.ends_with(mlc_manifest::source_file!("/absent/leaf"))
        }),
        "{error}"
    );
    assert!(
        error.lines().any(|line| {
            let path = line.trim();
            std::path::Path::new(path).is_absolute()
                && path.ends_with(&format!(
                    "/lib/x86_64-pc-windows-msvc/absent/leaf.{}",
                    mlc_manifest::SYMBOL_EXTENSION
                ))
        }),
        "{error}"
    );
}

#[test]
fn setup_prepares_packages_and_reuses_objects() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("packages/demo/1.0.0/source");
    fs::create_dir_all(&source).unwrap();
    fs::write(
        root.path().join("packages/packages.toml"),
        "[[Packages]]\nName='demo'\nVersion='1.0.0'\n[Packages.Source]\n",
    )
    .unwrap();
    fs::write(
        source.join("demo.mml"),
        "import demo::native;#[unsafe]# export func value()->i32{return demo::native::abs(-3);}",
    )
    .unwrap();
    fs::create_dir_all(source.join("demo")).unwrap();
    fs::write(source.join("demo/native.h"), "int32_t abs(int32_t value);").unwrap();
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_mlc"))
            .current_dir(root.path())
            .env("MLC", root.path())
            .args([
                "setup",
                "--debug",
                "--triplet",
                "x86_64-pc-windows-msvc",
                "--linker",
                "missing",
                "--archiver",
                "missing",
            ])
            .output()
            .unwrap()
    };
    success(run());
    let declaration = source.join(".compiled/declarations/x86_64-pc-windows-msvc/demo/native.sym");
    assert!(declaration.is_file());
    assert_eq!(
        artifacts::load(&declaration)
            .unwrap()
            .manifest
            .config
            .object,
        artifacts::ObjectMode::None
    );
    let object = source.join(".compiled/build/objects/debug/x86_64-pc-windows-msvc/demo.obj");
    assert!(object.is_file(), "{}", object.display());
    let modified = fs::metadata(&object).unwrap().modified().unwrap();
    success(run());
    assert_eq!(fs::metadata(object).unwrap().modified().unwrap(), modified);
    assert!(!root.path().join("objects").exists());
    assert!(!root.path().join("lib").exists());
}
#[test]
fn setup_missing_catalogue_reports_its_path() {
    let root = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root.path())
        .env("MLC", root.path())
        .arg("setup")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(
            &root
                .path()
                .join("packages/packages.toml")
                .display()
                .to_string()
        )
    );
}

#[cfg(windows)]
#[test]
fn driver_value_arguments_and_frozen_parallel_injections() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("config.toml"), "").unwrap();
    fs::write(
        root.join("Project.toml"),
        r#"
[Project]
Name="demo"
Version="1.0.0"
OutputDir="build"
[[Project.Targets]]
Name="app"
Entry="app.mml"
Type="bin"
[[Project.Targets.Requires]]
Name="make"
Version="1.0.0"
Type="Driver"
[[Project.Targets]]
Name="make"
Entry="make.mml"
Type="driver"
Requires = [{ Name="std", Version="Latest", Type="Source" }]
"#,
    )
    .unwrap();
    fs::write(root.join("make.mml"),r#"
import std::reflection;
import std::base;
import std::ctfe;
export unit Options { pub number: i32; }
export enum Choice(i32) { First(8), Second(20) }
export driver func generate(token:std::reflection::Unit, var data: Options, nums:[i32:2], mode:Choice, msg:str)->std::reflection::Code<std::reflection::Module>{
    std::ctfe::println!(msg);
    data.number -= nums[0];
    if(data.number != nums[1]) { return std::reflection::Code<std::reflection::Module>{std::base::String::from("invalid")}; }
    if(mode == Choice::First){return std::reflection::Code<std::reflection::Module>{std::base::String::from("unit Created {} func left()->i32 {return 10;}")};}
    return std::reflection::Code<std::reflection::Module>{std::base::String::from("func right()->i32 {return 10;}")};
}
"#).unwrap();
    let run = |unit: &str| {
        fs::write(
            root.join("app.mml"),
            r#"
import make;
import std::meta;
unit Input {}
inject make::generate#(std::meta::code_of(Input), Options{2+3}, [2,3], Choice::First, "first");
inject make::generate#(std::meta::code_of(TOKEN), Options{5}, [2,3], Choice::Second, "second");
func main()->i32{return left()-right();}
"#
            .replace("TOKEN", unit),
        )
        .unwrap();
        Command::new(env!("CARGO_BIN_EXE_mlc"))
            .current_dir(root)
            .env("MLC", support::library())
            .args(["run", "app", "--ctfe-out", "--config", "config.toml"])
            .output()
            .unwrap()
    };
    for _ in 0..2 {
        let result = success(run("Input"));
        let log = String::from_utf8_lossy(&result.stdout);
        assert!(log.contains("first") && log.contains("second"), "{log}");
    }
    let bad = run("Created");
    let error = String::from_utf8_lossy(&bad.stderr);
    assert!(
        !bad.status.success() && error.contains("Created") && error.contains("inject"),
        "{error}"
    );
}
