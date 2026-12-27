use crate::{LinkRequest, Linker, OutputKind, run_linker, targets};
use std::{
    path::{Path, PathBuf},
    process::Command,
};

/// Lower merged bitcode into the supplied object path and return final link inputs.
pub type PostLto<'a> = dyn Fn(&[u8], &Path) -> Result<Vec<PathBuf>, String> + 'a;

pub struct Lld<'a> {
    pub tool: &'a Path,
    pub runtime: &'a Path,
    pub post_lto: Option<&'a PostLto<'a>>,
}

impl Linker for Lld<'_> {
    fn emit(&self, request: &LinkRequest<'_>, staged: &Path) -> Result<(), String> {
        let stage = staged.parent().expect("staged output has a parent");
        let lld = self.tool;
        let LinkRequest {
            triplet,
            objects,
            output,
            kind,
            ..
        } = *request;
        let mut command = Command::new(lld);
        if !lld.is_file() {
            return Err(format!("Distribution linker not found: {}", lld.display()));
        }
        let runtime = self.runtime;
        let profile = targets::profile(triplet)?;
        command.args(profile.arguments(runtime, objects, staged, kind)?);
        if let Some(post_lto) = self.post_lto {
            if triplet.ends_with("-msvc") {
                command.args(["/opt:lldlto=3,lldltocgo=3", "/lldemit:llvm"]);
            } else {
                command.args(["--lto-O3", "--lto-CGO3", "--Xlink=/lldemit:llvm"]);
            }
            command.args(request.args);
            run_linker(&mut command, stage, request.warning)?;
            let merged = stage.join("post-lto.obj");
            let bitcode =
                std::fs::read(staged).map_err(|e| format!("Reading Full LTO output: {e}"))?;
            let inputs = post_lto(&bitcode, &merged)?;
            command = Command::new(lld);
            command.args(profile.arguments(runtime, &inputs, staged, kind)?);
        }
        if request.debug {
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
        if kind == OutputKind::Shared && triplet.contains("windows") {
            let import = staged.with_extension(mlc_manifest::WINDOWS_LIBRARY_EXTENSION);
            if triplet.ends_with("msvc") {
                command.arg(format!("/implib:{}", import.display()));
            } else {
                command.arg(format!("--out-implib={}", import.display()));
            }
        }
        command.args(request.args);

        run_linker(&mut command, stage, request.warning)
    }
}
