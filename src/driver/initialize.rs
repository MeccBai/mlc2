//! Create a new project without modifying an existing directory.
use mlc_builder::project::{BuildMode, Project, ProjectFile, Target, TargetKind};
use std::{fs, path::Path};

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
            embedded: false,
            startup: None,
            board: None,
            linker_script: None,
            cpu: None,
            mode: None,
            std_type: None,
            lib_dirs: None,
            lib_cache_dir: None,
            triplet: None,
            name: name.into(),
            version: "0.1.0".into(),
            output_dir: "build".into(),
            targets: vec![Target {
                strict: false,
                public: vec![],
                requires: vec![],
                mode: None,
                std_type: None,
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
    fs::write(source.join(mlc_manifest::source_file!("main")), "import std;\n\nfunc main()->i32 {\n    std::println!(\"Hello, world!\");\n    return 0;\n}\n")
        .map_err(|error| format!("{}: {error}", source.join(mlc_manifest::source_file!("main")).display()))?;
    crate::output::info(format!(
        "Created project {} at {}",
        name,
        destination.display()
    ));
    Ok(0)
}
