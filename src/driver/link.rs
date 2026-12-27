use crate::cli::Cli;
use mlc_builder::{
    project::{BuildMode, TargetKind},
    schedule::NodeResult,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use mlc_linker::{LinkRequest, Lld, OutputKind, targets};

pub fn archiver_path(cli: &Cli) -> Result<PathBuf, String> {
    if let Some(path) = &cli.archiver {
        return Ok(path.clone());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(exe
        .parent()
        .ok_or("Compiler has no parent")?
        .join(mlc_manifest::TOOLS_DIR)
        .join(format!("llvm-ar{}", mlc_manifest::EXE_SUFFIX)))
}

pub fn linker_path(cli: &Cli, triplet: &str) -> Result<PathBuf, String> {
    let root = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(cli.linker.clone().unwrap_or(
        root.parent()
            .ok_or("Compiler has no parent")?
            .join(mlc_manifest::TOOLS_DIR)
            .join(format!(
                "{}{}",
                targets::profile(triplet)?.linker,
                mlc_manifest::EXE_SUFFIX
            )),
    ))
}

fn runtime_path(cli: &Cli, triplet: &str) -> Result<PathBuf, String> {
    if let Some(path) = &cli.runtime_dir {
        return Ok(path.clone());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(exe
        .parent()
        .ok_or("Compiler has no parent")?
        .join(mlc_manifest::RUNTIMES_DIR)
        .join(triplet))
}

pub fn runtime_files(cli: &Cli, triplet: &str) -> Result<Vec<PathBuf>, String> {
    let root = runtime_path(cli, triplet)?;
    let mut files = targets::profile(triplet)?.runtime_files(&root)?;
    files.sort();
    files.retain(|path| path.is_file());
    Ok(files)
}

pub fn output_path(root: &Path, stem: &str, kind: TargetKind, triplet: &str) -> PathBuf {
    let windows = triplet.contains("windows");
    root.join(match kind {
        TargetKind::Bin if windows => format!("{stem}.{}", mlc_manifest::WINDOWS_EXE_EXTENSION),
        TargetKind::Bin => stem.to_owned(),
        TargetKind::Static => {
            if windows {
                format!("{stem}.{}", mlc_manifest::WINDOWS_LIBRARY_EXTENSION)
            } else {
                format!("lib{stem}.{}", mlc_manifest::UNIX_ARCHIVE_EXTENSION)
            }
        }
        TargetKind::Driver => unreachable!("Driver uses the host linker"),
        TargetKind::Shared => {
            if windows {
                format!("{stem}.{}", mlc_manifest::WINDOWS_SHARED_EXTENSION)
            } else if triplet.ends_with("-apple-darwin") {
                format!("lib{stem}.{}", mlc_manifest::DARWIN_SHARED_EXTENSION)
            } else {
                format!("lib{stem}.{}", mlc_manifest::ELF_SHARED_EXTENSION)
            }
        }
    })
}

/// The build key for a cached source object includes its mode. Use the
/// committed path, including any fallback, rather than predicting paths.
pub(super) fn release_inputs<'a>(
    results: &'a [NodeResult],
    overrides: &HashMap<String, BuildMode>,
    supplement: Option<&'a Path>,
) -> HashMap<&'a Path, BuildMode> {
    let mut known = HashMap::with_capacity(results.len());
    for node in results {
        if let NodeResult::Built(a) | NodeResult::Cached(a) = node
            && let Some(path) = a.object.as_deref()
        {
            let name = &a.manifest.config.module_name;
            known.insert(
                path,
                overrides.get(name).copied().unwrap_or(BuildMode::Release),
            );
        }
    }
    if let Some(path) = supplement {
        known.insert(path, BuildMode::Release);
    }
    known
}

fn post_lto_inputs(
    merged: PathBuf,
    objects: &[PathBuf],
    known: &HashMap<&Path, BuildMode>,
) -> Result<Vec<PathBuf>, String> {
    use std::io::Read;
    let mut inputs = vec![merged];
    for path in objects {
        let bitcode = match known.get(path.as_path()) {
            Some(mode) => *mode == BuildMode::Release,
            None => {
                // Declarations and external inputs can contain either native
                // objects or bitcode regardless of the consuming profile.
                let mut magic = [0; 4];
                std::fs::File::open(path)
                    .and_then(|mut file| file.read_exact(&mut magic))
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                magic == *b"BC\xc0\xde" || magic == [0xde, 0xc0, 0x17, 0x0b]
            }
        };
        if !bitcode {
            inputs.push(path.clone());
        }
    }
    Ok(inputs)
}

pub fn link(
    cli: &Cli,
    objects: &[PathBuf],
    output: &Path,
    kind: TargetKind,
    triplet: &str,
    mode: BuildMode,
    known: &HashMap<&Path, BuildMode>,
) -> Result<(), String> {
    let kind = match kind {
        TargetKind::Static => {
            return mlc_linker::archive(
                &archiver_path(cli)?,
                objects,
                output,
                crate::output::warning,
            );
        }
        TargetKind::Bin => OutputKind::Bin,
        TargetKind::Shared => OutputKind::Shared,
        TargetKind::Driver => unreachable!("Driver uses the host linker"),
    };
    let post_lto = |bitcode: &[u8], merged: &Path| {
        mlc_builder::llvm::IrCompiler::with_optimization(triplet, true)
            .and_then(|compiler| compiler.emit_post_lto(bitcode, merged))
            .map_err(|e| format!("Post-LTO inlining failed: {e}"))?;
        post_lto_inputs(merged.to_owned(), objects, known)
    };
    let backend = Lld {
        tool: &linker_path(cli, triplet)?,
        runtime: &runtime_path(cli, triplet)?,
        post_lto: if mode == BuildMode::Release {
            Some(&post_lto)
        } else {
            None
        },
    };
    mlc_linker::link(
        &backend,
        &LinkRequest {
            objects,
            output,
            kind,
            triplet,
            debug: mode.debug_info(),
            args: &cli.link_args,
            warning: crate::output::warning,
        },
    )
}

#[cfg(test)]
#[test]
fn post_lto_reuses_source_modes_and_probes_only_unknown_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let file = |name: &str| dir.path().join(name);
    // The known files deliberately do not exist. A redundant probe would fail.
    let bitcode = file("release.obj");
    let native = file("optimized-native.obj");
    let generic = file("instances.obj");
    let external = file("external.obj");
    let wrapped = file("wrapped.obj");
    let archive = file("external.lib");
    std::fs::write(&external, b"BC\xc0\xde").unwrap();
    std::fs::write(&wrapped, [0xde, 0xc0, 0x17, 0x0b]).unwrap();
    std::fs::write(&archive, b"!<arch>\n").unwrap();
    let mut known = release_inputs(&[], &HashMap::new(), Some(&generic));
    known.insert(bitcode.as_path(), BuildMode::Release);
    known.insert(native.as_path(), BuildMode::RelWithInfo);
    let objects = [
        bitcode.clone(),
        external,
        native.clone(),
        generic.clone(),
        wrapped,
        archive.clone(),
    ];
    let merged = file("post-lto.obj");
    assert_eq!(
        post_lto_inputs(merged.clone(), &objects, &known).unwrap(),
        [merged.clone(), native.clone(), archive]
    );
    let missing = file("missing.lib");
    assert!(
        post_lto_inputs(merged, &[missing], &known)
            .unwrap_err()
            .contains("missing.lib")
    );
}
