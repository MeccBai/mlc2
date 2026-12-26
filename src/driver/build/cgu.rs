use super::cache;
use mlc_builder::{artifacts::content_hash, llvm::IrCompiler, plan::BuildPlan};
use rayon::prelude::*;
use std::path::{Path, PathBuf};

pub(super) struct Unit {
    name: String,
    ir: String,
}

/// The first unit stays in the regular module cache. Additional units are
/// independent link inputs, checked by the same dependency snapshot as user OBJ files.
pub(super) fn partition(plan: &BuildPlan, modules: &mut [(usize, String)]) -> Vec<Unit> {
    modules
        .par_iter_mut()
        .map(|(id, ir)| {
            let target = &plan.targets[*id];
            if !target.project_source {
                return Vec::new();
            }
            let Some(parts) = mlc_builder::llvm::codegen_units(ir) else {
                return Vec::new();
            };
            let mut parts = parts.into_iter();
            *ir = parts.next().unwrap();
            let stem = content_hash(target.module_name.as_bytes());
            parts
                .enumerate()
                .map(|(i, ir)| Unit {
                    name: format!("{stem}-{i}"),
                    ir,
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>()
        .into_iter()
        .flatten()
        .collect()
}

pub(super) fn emit(units: Vec<Unit>, output: &Path, triplet: &str) -> Result<Vec<PathBuf>, String> {
    if units.is_empty() {
        return Ok(Vec::new());
    }
    let dir = output.join(".cgu");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    units
        .into_par_iter()
        .map(|unit| {
            let path = dir
                .join(unit.name)
                .with_extension(mlc_manifest::object_extension(triplet));
            let key = format!(
                "cgu-v1-{}-{triplet}-{}",
                mlc_manifest::BUILD_NUMBER,
                content_hash(unit.ir.as_bytes())
            );
            if !cache::matches(&path, &key) {
                let temp = tempfile::NamedTempFile::new_in(&dir)
                    .map_err(|e| e.to_string())?
                    .into_temp_path();
                IrCompiler::with_optimization(triplet, false)
                    .and_then(|compiler| compiler.emit(unit.ir, &temp))
                    .map_err(|e| e.to_string())?;
                temp.persist(&path).map_err(|e| e.to_string())?;
                cache::record(&path, &key)?;
            }
            Ok(path)
        })
        .collect::<Vec<_>>()
        .into_iter()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_units_recover_missing_or_damaged_objects() {
        let dir = tempfile::tempdir().unwrap();
        let target = mlc_manifest::Target::default();
        let build = || {
            let units = ["one", "two"].map(|name| Unit {
                name: name.into(),
                ir: format!("define i32 @{name}() {{ ret i32 42 }}"),
            });
            emit(Vec::from(units), dir.path(), target.triplet()).unwrap()
        };
        let paths = build();
        assert_eq!(paths.len(), 2);
        let first = std::fs::metadata(&paths[0]).unwrap().modified().unwrap();
        std::fs::write(&paths[1], b"damaged").unwrap();
        assert_eq!(build(), paths);
        assert!(std::fs::metadata(&paths[1]).unwrap().len() > 7);
        std::fs::remove_file(&paths[1]).unwrap();
        assert_eq!(build(), paths);
        assert!(paths[1].is_file());
        assert_eq!(
            std::fs::metadata(&paths[0]).unwrap().modified().unwrap(),
            first
        );
    }
}
