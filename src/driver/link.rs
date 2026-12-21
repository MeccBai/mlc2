use crate::cli::Cli;
use mlc_builder::project::TargetKind;
use std::{
    path::{Path, PathBuf},
    process::Command,
};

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

pub fn link(
    cli: &Cli,
    objects: &[PathBuf],
    output: &Path,
    kind: TargetKind,
    triplet: &str,
    mode: mlc_builder::project::BuildMode,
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
        if mode == mlc_builder::project::BuildMode::Release {
            if triplet.ends_with("-msvc") {
                command.args(["/opt:lldlto=3,lldltocgo=3", "/lldemit:llvm"]);
            } else {
                command.args(["--lto-O3", "--lto-CGO3", "--Xlink=/lldemit:llvm"]);
            }
            command.args(&cli.link_args);
            run_linker(&mut command)?;
            let merged = staging.path().join("post-lto.obj");
            let bitcode =
                std::fs::read(&staged).map_err(|e| format!("Reading Full LTO output: {e}"))?;
            mlc_builder::llvm::IrCompiler::with_optimization(triplet, true)
                .and_then(|compiler| compiler.emit_post_lto(&bitcode, &merged))
                .map_err(|e| format!("Post-LTO inlining failed: {e}"))?;
            // Replace only direct bitcode inputs. Keep native objects, archives and import libraries.
            let mut inputs = vec![merged];
            for path in objects {
                use std::io::Read;
                let mut magic = [0; 4];
                let mut file =
                    std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
                file.read_exact(&mut magic)
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                if magic != *b"BC\xc0\xde" && magic != [0xde, 0xc0, 0x17, 0x0b] {
                    inputs.push(path.clone());
                }
            }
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
    run_linker(&mut command)?;
    publish(debug, kind, triplet, parent, &staged, output)
}

fn run_linker(command: &mut Command) -> Result<(), String> {
    let result = command.output().map_err(|e| {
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
    parent: &Path,
    staged: &Path,
    output: &Path,
) -> Result<(), String> {
    if debug && kind != TargetKind::Static {
        let published = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
        std::fs::copy(
            staged.with_extension(mlc_manifest::PDB_EXTENSION),
            published.path(),
        )
        .map_err(|e| e.to_string())?;
        published
            .persist(output.with_extension(mlc_manifest::PDB_EXTENSION))
            .map_err(|e| e.to_string())?;
    }
    if kind == TargetKind::Shared && triplet.contains("windows") {
        let import = staged.with_extension(mlc_manifest::WINDOWS_LIBRARY_EXTENSION);
        if import.is_file() {
            std::fs::copy(
                import,
                output.with_extension(mlc_manifest::WINDOWS_LIBRARY_EXTENSION),
            )
            .map_err(|e| e.to_string())?;
        }
    }
    let published = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    std::fs::copy(staged, published.path()).map_err(|e| e.to_string())?;
    published.persist(output).map_err(|e| e.to_string())?;
    Ok(())
}
