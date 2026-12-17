//! Test executables use exactly the production MSVC linker argument table.
#[allow(dead_code)]
#[path = "../../src/driver/link/targets.rs"]
mod targets;
use mlc_builder::project::TargetKind;
use mlc_manifest::Target;
use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
};

pub fn link(objects: &[PathBuf], executable: &Path) -> Output {
    let test = std::env::current_exe().unwrap();
    let directory = test.parent().unwrap();
    let installation = if directory.file_name().is_some_and(|name| name == "deps") {
        directory.parent().unwrap()
    } else {
        directory
    };
    let target = Target::default();
    let linker = linker(installation, target);
    let runtime = runtime(installation, target);
    let args = targets::profile(target.triplet())
        .unwrap()
        .arguments(&runtime, objects, executable, TargetKind::Bin)
        .unwrap();
    Command::new(linker)
        .args(args)
        .output()
        .expect("Install lld-link or set MLC_TEST_LLD_LINK")
}

pub fn linker(installation: &Path, target: Target) -> std::ffi::OsString {
    let linker_name = target.linker();
    let bundled = installation
        .join("tools")
        .join(format!("{linker_name}.exe"));
    let configured = match linker_name {
        "lld-link" => std::env::var_os("MLC_TEST_LLD_LINK"),
        _ => None,
    };
    configured.unwrap_or_else(|| {
        let repository = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tools")
            .join(format!("{linker_name}.exe"));
        if repository.is_file() {
            repository.into_os_string()
        } else if bundled.is_file() {
            bundled.into_os_string()
        } else {
            std::env::var_os("PATH")
                .into_iter()
                .flat_map(|paths| std::env::split_paths(&paths).collect::<Vec<_>>())
                .map(|dir| dir.join(format!("{linker_name}.exe")))
                .find(|candidate| candidate.is_file())
                .unwrap_or(bundled)
                .into_os_string()
        }
    })
}

pub fn runtime(installation: &Path, target: Target) -> PathBuf {
    if let Some(path) = std::env::var_os("MLC_TEST_RUNTIME_DIR") {
        return path.into();
    }
    let repository = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("runtimes")
        .join(target.triplet());
    if repository.is_dir() && (target != Target::default() || repository.join("ucrt.lib").is_file()) {
        return repository;
    }
    let bundled = installation
        .join("runtimes")
        .join(target.triplet());
    if bundled.is_dir() {
        return bundled;
    }
    // Developer tests may run from target/debug rather than the installed MLC tree.
    // Reuse that installation's CRT if mlc.exe is already available on PATH.
    if let Some(path) = std::env::var_os("PATH") {
        for root in std::env::split_paths(&path) {
            let runtime = root.join("runtimes").join(target.triplet());
            if root.join("mlc.exe").is_file() && runtime.join("ucrt.lib").is_file() {
                return runtime;
            }
        }
    }
    bundled // The production profile can still discover VS/SDK libraries.
}

/// C is needed only for instrumentation fixtures, never as the linker driver.
#[allow(dead_code)]
pub fn compile_c(source: &Path, directory: &Path) -> PathBuf {
    let object = directory
        .join(source.file_stem().unwrap())
        .with_extension("obj");
    let compiler = std::env::var_os("MLC_TEST_CLANG_CL").unwrap_or_else(|| "clang-cl".into());
    let output = Command::new(compiler)
        .arg(format!("--target={}", Target::default().triplet()))
        .args(["/nologo", "/c", "/MD", "/clang:-std=c11"])
        .arg(source)
        .arg(format!("/Fo{}", object.display()))
        .output()
        .expect("Install clang-cl or set MLC_TEST_CLANG_CL to compile C fixtures");
    assert!(
        output.status.success(),
        "C fixture {}:\n{}\n{}",
        source.display(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    object
}
