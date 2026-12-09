use std::path::{Path, PathBuf};

use mlc_builder::project::{Project, ProjectFile, TargetKind};
use mlc_core::diagnostic::Report;

pub(super) type Selection = (PathBuf, Option<String>, TargetKind);

pub(super) fn source(root: &Path, requested: Option<&str>) -> Option<Selection> {
    let path = Path::new(requested?);
    (path.extension()? == mlc_manifest::SOURCE_EXTENSION)
        .then(|| (root.join(path), None, TargetKind::Bin))
}

pub(super) fn load_project(root: &Path) -> Result<Project, Report> {
    load_project_file(root).map(|file| file.project)
}

pub(super) fn load_project_file(root: &Path) -> Result<ProjectFile, Report> {
    ProjectFile::load(root)?.ok_or_else(|| {
        format!(
            "Project.toml not found\nExpected paths:\n  {}\n  {}",
            root.join("Project.toml").display(),
            root.join("project.toml").display()
        )
        .into()
    })
}

pub(super) fn for_build(
    root: &Path,
    project: Project,
    requested: Option<&str>,
) -> Result<Vec<Selection>, Report> {
    let targets: Vec<_> = project
        .targets
        .into_iter()
        .filter(|target| requested.is_none_or(|name| target.name == name))
        .map(|target| (target.source_path(root), Some(target.name), target.kind))
        .collect();
    if targets.is_empty() {
        return Err("No matching project target".into());
    }
    Ok(targets)
}

pub(super) fn for_run(
    root: &Path,
    project: Project,
    requested: Option<&str>,
) -> Result<Selection, Report> {
    if project.embedded {
        return Err("Use mlc build to compile firmware".into());
    }
    let mut targets = project
        .targets
        .into_iter()
        .filter(|target| match requested {
            Some(name) => target.name == name,
            None => target.kind == TargetKind::Bin,
        });
    let target = targets.next().ok_or_else(|| match requested {
        Some(name) => format!("No matching project target: {name}"),
        None => "No bin target in Project.toml".into(),
    })?;
    if let Some(second) = targets.next() {
        let mut names = vec![target.name, second.name];
        names.extend(targets.map(|target| target.name));
        return Err(match requested {
            Some(name) => format!("Duplicate project target name: {name}"),
            None => format!(
                "Multiple bin targets: {}. Specify one with mlc run <target>",
                names.join(", ")
            ),
        }
        .into());
    }
    Ok((target.source_path(root), Some(target.name), target.kind))
}
