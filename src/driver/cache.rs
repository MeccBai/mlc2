//! Content-validated caches for supplemental objects and final link products.
use super::link;
use crate::cli::Cli;
use mlc_builder::artifacts::content_hash;
use mlc_builder::{paths::PathResolver, project::TargetKind};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

pub(super) fn sidecar(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".cache");
    PathBuf::from(name)
}

/// Include tool content and search environment, not just the command spelling.
fn tool_path(command: &Path) -> Option<PathBuf> {
    let mut candidates = vec![command.to_owned()];
    if command.components().count() == 1 {
        if let Some(search) = std::env::var_os("PATH") {
            for root in std::env::split_paths(&search) {
                candidates.push(root.join(command));
                #[cfg(windows)]
                if command.extension().is_none() {
                    for extension in std::env::var("PATHEXT")
                        .unwrap_or_else(|_| ".EXE;.CMD;.BAT".into())
                        .split(';')
                    {
                        let mut name = command.as_os_str().to_owned();
                        name.push(extension);
                        candidates.push(root.join(name));
                    }
                }
            }
        }
    }
    candidates
        .into_iter()
        .find_map(|path| path.canonicalize().ok().filter(|p| p.is_file()))
}

pub(super) fn matches(path: &Path, key: &str) -> bool {
    let Ok(record) = fs::read_to_string(sidecar(path)) else {
        return false;
    };
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    record == format!("{key}\n{}\n", content_hash(&bytes))
}

pub(super) fn record(path: &Path, key: &str) -> Result<(), String> {
    let bytes = fs::read(path).map_err(|error| error.to_string())?;
    let parent = path.parent().ok_or("Cache output has no parent")?;
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
    writeln!(file, "{key}\n{}", content_hash(&bytes)).map_err(|error| error.to_string())?;
    file.as_file()
        .sync_all()
        .map_err(|error| error.to_string())?;
    file.persist(sidecar(path))
        .map_err(|error| error.to_string())?;
    Ok(())
}

pub(super) fn link_context(
    cli: &Cli,
    paths: &PathResolver,
    kind: TargetKind,
    debug: bool,
) -> Result<(String, bool, Vec<PathBuf>), String> {
    let linker = if kind == TargetKind::Static {
        link::archiver_path(cli)?
    } else {
        link::linker_path(cli, &paths.triplet)?
    };
    let tool = tool_path(&linker);
    let lld = if kind == TargetKind::Static {
        None
    } else {
        Some(link::runtime_files(cli, &paths.triplet)?)
    };
    let environment = [
        "PATH",
        "LIB",
        "LIBPATH",
        "INCLUDE",
        "WindowsSdkDir",
        "VCToolsInstallDir",
    ]
    .map(|name| {
        (
            name,
            std::env::var_os(name).map(|value| value.to_string_lossy().into_owned()),
        )
    });
    let link_key = mlc_builder::artifacts::semantic_hash(&(
        "native-lld-table-v2",
        paths
            .mode
            .optimized()
            .then_some(mlc_builder::llvm::OPTIMIZATION_PIPELINE),
        debug,
        &paths.triplet,
        format!("{kind:?}"),
        &cli.linker,
        &cli.archiver,
        &cli.link_args,
        &tool,
        &lld,
        environment,
    ))?;

    let reusable = tool.is_some() && cli.link_args.is_empty();
    let files = tool.into_iter().chain(lld.into_iter().flatten()).collect();
    Ok((link_key, reusable, files))
}

pub(super) fn products(
    artifact: &Path,
    kind: TargetKind,
    triplet: &str,
    debug: bool,
) -> Vec<PathBuf> {
    let mut files = vec![artifact.to_owned()];
    if kind == TargetKind::Shared && triplet.contains("windows") {
        files.push(artifact.with_extension(mlc_manifest::WINDOWS_LIBRARY_EXTENSION));
    }
    if debug && kind != TargetKind::Static {
        files.push(artifact.with_extension(mlc_manifest::PDB_EXTENSION));
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_validates_inputs_and_output_contents() {
        let root = tempfile::tempdir().unwrap();
        let output = root.path().join("main.obj");
        assert!(!matches(&output, "key"));
        fs::write(&output, b"object").unwrap();
        record(&output, "key").unwrap();
        assert!(matches(&output, "key"));
        assert!(!matches(&output, "changed-input"));
        fs::write(&output, b"modified").unwrap();
        assert!(!matches(&output, "key"));
        record(&output, "key").unwrap();
        fs::write(sidecar(&output), "broken").unwrap();
        assert!(!matches(&output, "key"));
    }
}
