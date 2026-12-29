//! Prepare host drivers and link prebuilt package targets.
use super::*;
use mlc_builder::{artifacts, paths::PathResolver};
mod install;
pub(super) use install::install;
use std::{fs, io::Write, path::PathBuf};
fn contains(root: &Path, path: &Path) -> bool {
    root.canonicalize().is_ok_and(|root| path.starts_with(root))
}
// Project preparation runs before parallel dispatch. Only remember completed
// driver builds for this invocation, never infer freshness from file existence.
static BUILT_DRIVERS: std::sync::Mutex<std::collections::BTreeSet<PathBuf>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

pub(super) fn driver_built(library: &Path) -> bool {
    BUILT_DRIVERS.lock().unwrap().contains(library)
}

pub(super) fn prepare(
    cli: &Cli,
    global: &GlobalConfig,
    paths: &PathResolver,
    progress: &Progress,
) -> Result<(), Report> {
    thread_local! {
        static STACK: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    for (name, entry) in &paths.local_drivers {
        let library = paths.driver_library(name);
        if driver_built(&library) {
            continue;
        }
        STACK.with_borrow_mut(|stack| {
            if stack.contains(name) {
                return Err(format!(
                    "Driver dependency cycle: {} -> {name}",
                    stack.join(" -> ")
                ));
            }
            stack.push(name.clone());
            Ok(())
        })?;
        let mut child = cli.clone();
        child.command = Commands::Build {
            target: Some(name.clone()),
        };
        child.kind = None;
        let built = super::build(
            &child,
            global,
            &paths.project_root,
            entry,
            Some(name),
            TargetKind::Driver,
            progress,
            false,
        );
        STACK.with_borrow_mut(|stack| stack.pop());
        built?;
        BUILT_DRIVERS.lock().unwrap().insert(library);
    }
    Ok(())
}

pub(super) fn link_inputs(paths: &PathResolver, objects: &mut Vec<PathBuf>, kind: TargetKind) {
    objects.retain(|p| {
        !paths
            .packages
            .iter()
            .any(|package| package.library.is_some() && contains(&package.symbols, p))
    });
    if kind == TargetKind::Static {
        return;
    }
    for package in paths.packages.iter().rev() {
        if let Some(library) = &package.library {
            if !objects.contains(library) {
                objects.push(library.clone());
            }
        }
    }
}
pub(super) fn copy_runtimes(paths: &PathResolver, output: &Path) -> Result<(), String> {
    let mut names = std::collections::HashMap::new();
    for package in &paths.packages {
        if let Some(runtime) = &package.runtime {
            let name = runtime.file_name().ok_or("Runtime has no filename")?;
            let bytes = fs::read(runtime).map_err(|e| e.to_string())?;
            let hash = artifacts::content_hash(&bytes);
            if names
                .insert(name.to_owned(), hash.clone())
                .is_some_and(|old| old != hash)
            {
                return Err(format!(
                    "Conflicting package runtime filename: {}",
                    name.to_string_lossy()
                ));
            }
            let target = output.join(name);
            if target != *runtime && fs::read(&target).ok().as_deref() != Some(bytes.as_slice()) {
                let mut staged =
                    tempfile::NamedTempFile::new_in(output).map_err(|e| e.to_string())?;
                staged.write_all(&bytes).map_err(|e| e.to_string())?;
                staged.persist(target).map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(())
}
