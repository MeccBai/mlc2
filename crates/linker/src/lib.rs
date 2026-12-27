//! Native linking and atomic publication. No CLI, scheduler or LLVM dependency.
mod lld;
#[cfg(windows)]
mod response;
pub mod targets;

pub use lld::{Lld, PostLto};
use std::{
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputKind {
    Bin,
    Shared,
}

pub struct LinkRequest<'a> {
    pub objects: &'a [PathBuf],
    pub output: &'a Path,
    pub kind: OutputKind,
    pub triplet: &'a str,
    pub debug: bool,
    pub args: &'a [String],
    pub warning: fn(String),
}

/// Write the image and any companion files beside the supplied staging path.
/// The final output is untouched until the backend reports success.
pub trait Linker {
    fn emit(&self, request: &LinkRequest<'_>, staged: &Path) -> Result<(), String>;
}

fn stage(output: &Path) -> Result<(tempfile::TempDir, PathBuf), String> {
    let parent = output.parent().ok_or("Output has no parent")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let staging = tempfile::tempdir_in(parent).map_err(|e| e.to_string())?;
    let staged = staging
        .path()
        .join(output.file_name().ok_or("Output has no filename")?);

    Ok((staging, staged))
}

pub fn link(backend: &dyn Linker, request: &LinkRequest<'_>) -> Result<(), String> {
    let (_stage, staged) = stage(request.output)?;
    backend.emit(request, &staged)?;
    publish(
        request.debug,
        request.kind,
        request.triplet,
        &staged,
        request.output,
    )
}

pub fn archive(
    tool: &Path,
    objects: &[PathBuf],
    output: &Path,
    warning: fn(String),
) -> Result<(), String> {
    let (stage, staged) = stage(output)?;
    let mut command = Command::new(tool);
    command.arg("rcs").arg(&staged).args(objects);
    run_linker(&mut command, stage.path(), warning)?;
    replace(&staged, output)
}

fn replace(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::rename(from, to).map_err(|e| format!("Cannot publish {}: {e}", to.display()))
}
fn run_linker(command: &mut Command, _staging: &Path, warning: fn(String)) -> Result<(), String> {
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
        warning(String::from_utf8_lossy(&result.stderr).into_owned());
    }
    Ok(())
}

fn publish(
    debug: bool,
    kind: OutputKind,
    triplet: &str,
    staged: &Path,
    output: &Path,
) -> Result<(), String> {
    // Staging is inside the output directory. Each completed file is already
    // on the destination volume and can replace its predecessor atomically.
    if debug && triplet.contains("windows") {
        replace(
            &staged.with_extension(mlc_manifest::PDB_EXTENSION),
            &output.with_extension(mlc_manifest::PDB_EXTENSION),
        )?;
    }
    if kind == OutputKind::Shared && triplet.contains("windows") {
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
        OutputKind::Shared,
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
            OutputKind::Bin,
            "x86_64-pc-windows-gnu",
            &staged,
            &output
        )
        .is_err()
    );
    assert_eq!(std::fs::read(output).unwrap(), b"new");
}

#[test]
fn failed_backend_never_publishes_partial_image() {
    struct Failing;
    impl Linker for Failing {
        fn emit(&self, _: &LinkRequest<'_>, staged: &Path) -> Result<(), String> {
            std::fs::write(staged, b"partial").unwrap();
            Err("link failed".into())
        }
    }
    let root = tempfile::tempdir().unwrap();
    let output = root.path().join("program");
    std::fs::write(&output, b"previous").unwrap();
    let request = LinkRequest {
        objects: &[],
        output: &output,
        kind: OutputKind::Bin,
        triplet: "x86_64-unknown-linux-gnu",
        debug: false,
        args: &[],
        warning: |_| {},
    };
    assert_eq!(link(&Failing, &request).unwrap_err(), "link failed");
    assert_eq!(std::fs::read(output).unwrap(), b"previous");
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
}
