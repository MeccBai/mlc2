//! Remove only a validated, project-local build output directory.
use mlc_builder::project::{BuildMode, ProjectFile};
use mlc_manifest::{COFF_OBJECT_EXTENSION, OBJECTS_DIR, UNIX_OBJECT_EXTENSION};
use std::{fs, io::ErrorKind, path::Path};

pub(super) fn run(
    root: &Path,
    output: Option<&Path>,
    all: bool,
) -> Result<i32, mlc_diagnostic::Report> {
    let configured = match output {
        Some(output) => output.to_path_buf(),
        None => ProjectFile::load(root)?
            .map(|file| file.project.output_dir)
            .unwrap_or_else(|| "build".into()),
    };
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    let requested = root.join(configured);
    let metadata = match fs::symlink_metadata(&requested) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            crate::output::info(format!("Nothing to clean: {}", requested.display()));
            return Ok(0);
        }
        Err(error) => return Err(format!("{}: {error}", requested.display()).into()),
    };
    let target = requested
        .canonicalize()
        .map_err(|error| format!("{}: {error}", requested.display()))?;
    if target == root || !target.starts_with(&root) {
        return Err(format!(
            "Refusing to clean outside the project or the project itself: {}",
            target.display()
        )
        .into());
    }
    if !metadata.is_dir() || metadata.is_symlink() {
        return Err(format!(
            "Refusing to clean a file or directory link: {}",
            requested.display()
        )
        .into());
    }
    if target.join(".git").exists()
        || target.join("Project.toml").exists()
        || target.join("project.toml").exists()
    {
        return Err(format!(
            "Refusing to clean a project directory: {}",
            target.display()
        )
        .into());
    }
    if all {
        fs::remove_dir_all(&target)
            .map_err(|error| format!("Cannot clean {}: {error}", target.display()))?;
        crate::output::info(format!("Removed {}", target.display()));
    } else {
        clean_products(&target).map_err(|e| format!("Cannot clean {}: {e}", target.display()))?;
        crate::output::info(format!("Cleaned build products in {}", target.display()));
    }
    Ok(0)
}

fn clean_products(root: &Path) -> std::io::Result<()> {
    let profiles = [
        BuildMode::Default,
        BuildMode::Debug,
        BuildMode::Release,
        BuildMode::RelWithInfo,
    ];
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let name = entry.file_name();
        if name == OBJECTS_DIR {
            clean_objects(&entry.path())?;
        } else if name == "ll"
            || name == "drivers"
            || profiles.iter().any(|mode| name == mode.directory())
        {
            fs::remove_dir_all(entry.path())?;
        }
    }
    remove_if_empty(root)
}

fn clean_objects(dir: &Path) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = entry.path();
        if kind.is_dir() {
            if entry.file_name() != ".frontend" {
                clean_objects(&path)?;
            }
        } else if kind.is_file() {
            let base = if path.extension().is_some_and(|e| e == "cache") {
                path.with_extension("")
            } else {
                path.clone()
            };
            if matches!(
                base.extension().and_then(|e| e.to_str()),
                Some(COFF_OBJECT_EXTENSION | UNIX_OBJECT_EXTENSION)
            ) {
                fs::remove_file(path)?;
            }
        }
    }
    remove_if_empty(dir)
}

fn remove_if_empty(dir: &Path) -> std::io::Result<()> {
    match fs::remove_dir(dir) {
        Err(e) if e.kind() == ErrorKind::DirectoryNotEmpty => Ok(()),
        result => result,
    }
}
