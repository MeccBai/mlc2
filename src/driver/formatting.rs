use mlc_diagnostic::{Diagnostic, Report};
// Formatting owns file discovery and publication, never build/import resolution.
use mlc_builder::project::{ProjectFile, TargetKind};
use mlc_formatter::{FormatError, RenamePlan, format};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

pub(super) fn run(
    cwd: &Path,
    input: Option<&Path>,
    rename: bool,
    progress: &super::Progress,
) -> Result<i32, Report> {
    progress.stage("Discovering sources", 0);
    let mut files = Vec::new();
    if let Some(input) = input {
        let file = cwd.join(input);
        let metadata = fs::symlink_metadata(&file).map_err(|e| error(&file, e))?;
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err(error(
                &file,
                "Expected a regular source file, not a directory or symlink",
            )
            .into());
        }
        let path = file.canonicalize().map_err(|e| error(&file, e))?;
        if library_source(&path) {
            return Err(error(&file, "Formatting library sources is disabled").into());
        }
        files.push(file);
    } else {
        let root = cwd
            .ancestors()
            .find(|root| root.join("Project.toml").is_file() || root.join("project.toml").is_file())
            .unwrap_or(cwd);
        if root
            .ancestors()
            .any(|part| part.file_name().is_some_and(|name| name == "packages"))
        {
            return Err(error(root, "Formatting library sources is disabled").into());
        }
        let project = ProjectFile::load(root)?;
        let mut excluded = vec![];
        if let Some(project) = project {
            if library_project(&project) {
                return Err(error(root, "Formatting library projects is disabled").into());
            }
            excluded.extend(library_roots(root, &project));
            excluded.push(root.join(project.project.output_dir));
            if let Some(cache) = project.project.lib_cache_dir {
                excluded.push(root.join(cache));
            }
            for target in project.project.targets {
                if let Some(cache) = target.lib_cache_dir {
                    excluded.push(root.join(cache));
                }
            }
        }
        // Canonical paths normalize '.', '..' and Windows path prefixes.
        let excluded: Vec<_> = excluded
            .into_iter()
            .filter_map(|p| p.canonicalize().ok())
            .collect();
        discover(root, &excluded, &mut files)?;
    }
    files.retain(|file| {
        !file
            .ancestors()
            .any(|part| part.file_name().is_some_and(|name| name == "packages"))
    });
    files.sort();
    let files = files
        .into_iter()
        .map(|file| {
            let source = fs::read_to_string(&file).map_err(|e| error(&file, e))?;
            Ok((file, source))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let plan = if rename {
        let mut plan = RenamePlan::default();
        for (file, source) in &files {
            plan.collect(source)
                .map_err(|issue| Report::new(source_diagnostics(file, source, issue)))?;
        }
        plan.validate()?;
        Some(plan)
    } else {
        None
    };
    progress.stage("Formatting sources", files.len());

    // Prepare every output first: one syntax error must not partially format a project.
    let mut changed = Vec::new();
    let mut diagnostics = Vec::new();
    for (file, source) in files {
        let output = match &plan {
            Some(plan) => plan.rewrite(&source),
            None => format(&source),
        };
        match output {
            Ok(output) if output != source => changed.push((file, source, output)),
            Ok(_) => progress.formatted(false),
            Err(issue) => diagnostics.extend(source_diagnostics(&file, &source, issue)),
        }
        progress.advance();
    }
    if !diagnostics.is_empty() {
        return Err(Report::new(diagnostics));
    }

    // Stage in the same directory, retaining permissions; never truncate originals.
    let mut staged = Vec::new();
    progress.stage("Staging formatted files", changed.len());
    for (file, source, output) in &changed {
        let mut temp =
            tempfile::NamedTempFile::new_in(file.parent().ok_or("Source has no parent")?)
                .map_err(|e| error(file, e))?;
        temp.write_all(output.as_bytes())
            .map_err(|e| error(file, e))?;
        let permissions = fs::metadata(file)
            .map_err(|e| error(file, e))?
            .permissions();
        temp.as_file()
            .set_permissions(permissions)
            .map_err(|e| error(file, e))?;
        if fs::read_to_string(file).map_err(|e| error(file, e))? != *source {
            return Err(error(file, "File changed during formatting; not overwritten").into());
        }
        staged.push((file, temp));
        progress.advance();
    }
    progress.stage("Writing formatted files", staged.len());
    for (file, temp) in staged {
        temp.persist(file).map_err(|e| error(file, e))?;
        progress.formatted(true);
        progress.advance();
        progress.clear();
        crate::output::info(format!("Formatted {}", file.display()));
    }
    progress.clear();
    crate::output::info(format!("{} file(s) formatted.", changed.len()));
    Ok(0)
}

fn library_roots(root: &Path, project: &ProjectFile) -> Vec<PathBuf> {
    project
        .project
        .targets
        .iter()
        .filter(|target| target.kind != TargetKind::Bin)
        .map(|target| target.source_path(root))
        .chain(
            project
                .project
                .packages
                .iter()
                .filter_map(|p| Some(root.join(p.source.as_ref()?).join(&p.name)))
                .flat_map(|module| {
                    [
                        module.with_extension(mlc_manifest::SOURCE_EXTENSION),
                        module,
                    ]
                }),
        )
        .chain(
            project
                .project
                .lib_dirs
                .iter()
                .flatten()
                .map(|path| root.join(path)),
        )
        .chain(
            project
                .project
                .targets
                .iter()
                .flat_map(|target| target.lib_dirs.iter().flatten())
                .map(|path| root.join(path)),
        )
        .collect()
}

fn library_source(path: &Path) -> bool {
    if path
        .ancestors()
        .any(|part| part.file_name().is_some_and(|name| name == "packages"))
    {
        return true;
    }
    path.ancestors()
        .skip(1)
        .find_map(|root| {
            ProjectFile::load(root)
                .ok()
                .flatten()
                .map(|project| (root, project))
        })
        .is_some_and(|(root, project)| {
            library_project(&project)
                || library_roots(root, &project).iter().any(|entry| {
                    entry
                        .canonicalize()
                        .is_ok_and(|entry| path.starts_with(entry))
                })
        })
}

fn library_project(project: &ProjectFile) -> bool {
    (!project.project.targets.is_empty() || !project.project.packages.is_empty())
        && project
            .project
            .targets
            .iter()
            .all(|target| target.kind != TargetKind::Bin)
}

fn discover(root: &Path, excluded: &[PathBuf], files: &mut Vec<PathBuf>) -> Result<(), String> {
    for entry in fs::read_dir(root).map_err(|e| error(root, e))? {
        let entry = entry.map_err(|e| error(root, e))?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|e| error(&path, e))?;
        // Do not escape the project, follow symlink cycles, or format dependencies via links.
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.')
                || matches!(
                    name.as_ref(),
                    "build" | "target" | "objects" | "tools" | "runtimes" | "packages"
                )
            {
                continue;
            }
            let canonical = path.canonicalize().map_err(|e| error(&path, e))?;
            if excluded
                .iter()
                .any(|excluded| canonical.starts_with(excluded))
                || ProjectFile::load(&path)
                    .ok()
                    .flatten()
                    .is_some_and(|project| library_project(&project))
            {
                continue;
            }
            discover(&path, excluded, files)?;
        } else if kind.is_file()
            && path
                .extension()
                .is_some_and(|extension| extension == mlc_manifest::SOURCE_EXTENSION)
        {
            if !excluded
                .iter()
                .any(|root| path.canonicalize().is_ok_and(|path| path.starts_with(root)))
            {
                files.push(path);
            }
        }
    }
    Ok(())
}

fn error(path: &Path, message: impl std::fmt::Display) -> String {
    format!("{}: {message}", path.display())
}

fn source_diagnostics(file: &Path, source: &str, issue: FormatError) -> Vec<Diagnostic> {
    let issues = match issue {
        FormatError::Lexical(issue) => vec![issue],
        FormatError::Syntax(issues) if !issues.is_empty() => issues,
        other => return vec![Diagnostic::error(error(file, other))],
    };
    let source: std::sync::Arc<str> = source.into();
    issues
        .into_iter()
        .map(|issue| {
            Diagnostic::error(issue.message).at(file.to_string_lossy(), source.clone(), issue.span)
        })
        .collect()
}
