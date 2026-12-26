use crate::cli::Cli;
use mlc_builder::{
    project::{BuildMode, TargetKind},
    schedule::NodeResult,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Command,
};

#[cfg(windows)]
mod response;
pub(crate) mod targets;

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
    let debug = mode.debug_info();
    let parent = output.parent().ok_or("Output has no parent")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let staging = tempfile::tempdir_in(parent).map_err(|e| e.to_string())?;
    let staged = staging
        .path()
        .join(output.file_name().ok_or("Output has no filename")?);
    let mut command = if kind == TargetKind::Static {
        let mut command = Command::new(archiver_path(cli)?);
        command.arg("rcs").arg(&staged).args(objects);
        command
    } else {
        let lld = linker_path(cli, triplet)?;
        let mut command = Command::new(&lld);
        if !lld.is_file() {
            return Err(format!("Distribution linker not found: {}", lld.display()));
        }
        let runtime = runtime_path(cli, triplet)?;
        let profile = targets::profile(triplet)?;
        command.args(profile.arguments(&runtime, objects, &staged, kind)?);
        if mode == BuildMode::Release {
            if triplet.ends_with("-msvc") {
                command.args(["/opt:lldlto=3,lldltocgo=3", "/lldemit:llvm"]);
            } else {
                command.args(["--lto-O3", "--lto-CGO3", "--Xlink=/lldemit:llvm"]);
            }
            command.args(&cli.link_args);
            run_linker(&mut command, staging.path())?;
            let merged = staging.path().join("post-lto.obj");
            let bitcode =
                std::fs::read(&staged).map_err(|e| format!("Reading Full LTO output: {e}"))?;
            mlc_builder::llvm::IrCompiler::with_optimization(triplet, true)
                .and_then(|compiler| compiler.emit_post_lto(&bitcode, &merged))
                .map_err(|e| format!("Post-LTO inlining failed: {e}"))?;
            let inputs = post_lto_inputs(merged, objects, known)?;
            command = Command::new(&lld);
            command.args(profile.arguments(&runtime, &inputs, &staged, kind)?);
        }
        if debug {
            let pdb = staged.with_extension(mlc_manifest::PDB_EXTENSION);
            if triplet.ends_with("msvc") {
                command
                    .arg("/debug:full")
                    .arg("/opt:noref")
                    .arg("/opt:noicf")
                    .arg(format!("/pdb:{}", pdb.display()))
                    .arg(format!(
                        "/pdbaltpath:{}",
                        output.with_extension(mlc_manifest::PDB_EXTENSION).display()
                    ));
            } else {
                command.arg(format!("--pdb={}", pdb.display())).arg(format!(
                    "--Xlink=/pdbaltpath:{}",
                    output.with_extension(mlc_manifest::PDB_EXTENSION).display()
                ));
            }
        }
        if kind == TargetKind::Shared && triplet.contains("windows") {
            let import = staged.with_extension(mlc_manifest::WINDOWS_LIBRARY_EXTENSION);
            if triplet.ends_with("msvc") {
                command.arg(format!("/implib:{}", import.display()));
            } else {
                command.arg(format!("--out-implib={}", import.display()));
            }
        }
        command.args(&cli.link_args);
        command
    };
    run_linker(&mut command, staging.path())?;
    publish(debug, kind, triplet, &staged, output)
}

fn run_linker(command: &mut Command, _staging: &Path) -> Result<(), String> {
    let result = command.output();
    #[cfg(windows)]
    let result = match result {
        // ERROR_FILENAME_EXCED_RANGE before launch. Never retry a linker failure.
        Err(e) if e.raw_os_error() == Some(206) => response::run(command, _staging),
        other => other,
    };
    let result = result.map_err(|e| {
        format!(
            "Cannot launch linker/archiver: {e}\nExpected executable: {}",
            command.get_program().to_string_lossy()
        )
    })?;
    if !result.status.success() {
        return Err(format!(
            "Link failed ({}):\n{}\n{}",
            result.status,
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        ));
    }
    if !result.stderr.is_empty() {
        crate::output::warning(String::from_utf8_lossy(&result.stderr).into_owned());
    }
    Ok(())
}

fn publish(
    debug: bool,
    kind: TargetKind,
    triplet: &str,
    staged: &Path,
    output: &Path,
) -> Result<(), String> {
    // Staging is inside the output directory. Each completed file is already
    // on the destination volume and can replace its predecessor atomically.
    let replace = |from: &Path, to: &Path| {
        std::fs::rename(from, to).map_err(|e| format!("Cannot publish {}: {e}", to.display()))
    };
    if debug && kind != TargetKind::Static {
        replace(
            &staged.with_extension(mlc_manifest::PDB_EXTENSION),
            &output.with_extension(mlc_manifest::PDB_EXTENSION),
        )?;
    }
    if kind == TargetKind::Shared && triplet.contains("windows") {
        let import = staged.with_extension(mlc_manifest::WINDOWS_LIBRARY_EXTENSION);
        if import.is_file() {
            replace(
                &import,
                &output.with_extension(mlc_manifest::WINDOWS_LIBRARY_EXTENSION),
            )?;
        }
    }
    replace(staged, output)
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

#[cfg(test)]
#[test]
fn publish_replaces_staged_outputs_without_copying() {
    let dir = tempfile::tempdir().unwrap();
    let stage = tempfile::tempdir_in(dir.path()).unwrap();
    let output = dir.path().join("sample.dll");
    let staged = stage.path().join("sample.dll");
    for extension in ["dll", "lib", "pdb"] {
        std::fs::write(output.with_extension(extension), b"old").unwrap();
        std::fs::write(staged.with_extension(extension), b"new").unwrap();
    }
    publish(
        true,
        TargetKind::Shared,
        "x86_64-pc-windows-gnu",
        &staged,
        &output,
    )
    .unwrap();
    for extension in ["dll", "lib", "pdb"] {
        assert_eq!(
            std::fs::read(output.with_extension(extension)).unwrap(),
            b"new"
        );
        assert!(!staged.with_extension(extension).exists());
    }
    assert!(
        publish(
            false,
            TargetKind::Bin,
            "x86_64-pc-windows-gnu",
            &staged,
            &output
        )
        .is_err()
    );
    assert_eq!(std::fs::read(output).unwrap(), b"new");
}
