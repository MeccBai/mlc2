//! Create a new project without modifying an existing directory.
use mlc_builder::project::{BuildMode, Project, ProjectFile, Target, TargetKind};
use std::{fs, path::Path};

const MAIN: &str = r#"import std;

func main() -> i32 {
    std::println!("Hello, world!");
    return 0;
}
"#;

pub(super) fn run(cwd: &Path, project: &Path) -> Result<i32, String> {
    let destination = cwd.join(project);
    let name = project
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty() && !name.contains(['/', '\\', ':']))
        .ok_or("Project must name a new directory")?;

    let config = ProjectFile {
        ctfe: Default::default(),
        safe: Default::default(),
        project: Project {
            check_interval: None,
            embedded: false,
            startup: None,
            board: None,
            linker_script: None,
            cpu: None,
            mode: None,
            lib_dirs: None,
            lib_cache_dir: None,
            triplet: None,
            name: name.into(),
            version: "0.1.0".into(),
            output_dir: "build".into(),
            packages: vec![],
            targets: vec![Target {
                check_config: Default::default(),
                strict: false,
                requires: mlc_builder::packages::default_requirements(),
                mode: None,
                lib_dirs: None,
                lib_cache_dir: None,
                triplet: None,
                name: name.into(),
                entry: mlc_manifest::source_file!("src/main").into(),
                kind: TargetKind::Bin,
                profile: Some(BuildMode::Default),
            }],
        },
    };
    let text = toml::to_string_pretty(&config).map_err(|error| error.to_string())?;
    fs::create_dir(&destination).map_err(|error| {
        format!(
            "Cannot create project directory: {error}\nExpected new directory: {}",
            destination.display()
        )
    })?;
    let source = destination.join("src");
    fs::create_dir(&source).map_err(|error| format!("{}: {error}", source.display()))?;
    fs::write(destination.join("Project.toml"), text)
        .map_err(|error| format!("{}: {error}", destination.join("Project.toml").display()))?;
    let main = source.join(mlc_manifest::source_file!("main"));
    fs::write(&main, MAIN).map_err(|error| format!("{}: {error}", main.display()))?;
    crate::output::info(format!(
        "Created project {} at {}",
        name,
        destination.display()
    ));
    Ok(0)
}
