use super::{BackendError, IrCompiler, codeview, emit};
use crate::project::BuildMode;
use std::cell::RefCell;

// Target machines stay on the creating worker. One slot bounds retained memory
// even when this worker compiles multiple projects or switches profiles.
thread_local! {
    static MACHINE: RefCell<Option<(BuildMode, IrCompiler)>> = const { RefCell::new(None) };
}

/// Reuse the worker's target machine, never its LLVM context or module.
/// The caller owns the resulting native object or pre-link Full LTO bitcode.
pub fn emit_cached_object(
    triplet: &str,
    ir: String,
    mode: BuildMode,
) -> Result<Vec<u8>, BackendError> {
    emit_group(triplet, [ir.as_str()].into_iter(), mode)
}

pub(crate) fn emit_group<'a>(
    triplet: &str,
    inputs: impl Iterator<Item = &'a str> + Clone,
    mode: BuildMode,
) -> Result<Vec<u8>, BackendError> {
    MACHINE.with_borrow_mut(|slot| {
        if !matches!(slot, Some((profile, compiler))
            if *profile == mode && compiler.triplet.to_bytes() == triplet.as_bytes())
        {
            *slot = Some((
                mode,
                IrCompiler::with_optimization(triplet, mode.optimized())?,
            ));
        }
        let compiler = &slot.as_ref().unwrap().1;
        let pipeline = compiler.pipeline(mode);
        let mut bytes = emit::memory(
            compiler.machine,
            &compiler.triplet,
            inputs.clone(),
            pipeline,
        )?;
        if pipeline != emit::Pipeline::FullLto
            && inputs.into_iter().any(|ir| compiler.needs_codeview(ir))
        {
            codeview::rewrite(&mut bytes).map_err(BackendError::Codegen)?;
        }
        Ok(bytes)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const IR: &str = "define i32 @sample(i32 %x) { %v = add i32 %x, 0 ret i32 %v }";

    #[test]
    fn worker_matches_disk_across_profiles_and_targets() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("sample.obj");
        for triplet in ["x86_64-pc-windows-msvc", "x86_64-unknown-linux-gnu"] {
            for mode in [
                BuildMode::Default,
                BuildMode::Debug,
                BuildMode::RelWithInfo,
                BuildMode::Release,
                BuildMode::Default,
            ] {
                IrCompiler::with_optimization(triplet, mode.optimized())
                    .unwrap()
                    .emit_target(IR.into(), &file, mode)
                    .unwrap();
                let expected = std::fs::read(&file).unwrap();
                assert_eq!(
                    emit_cached_object(triplet, IR.into(), mode).unwrap(),
                    expected
                );
                assert_eq!(
                    emit_cached_object(triplet, IR.into(), mode).unwrap(),
                    expected
                );
            }
        }
    }

    #[test]
    fn failed_module_does_not_poison_worker() {
        let target = mlc_manifest::Target::default().triplet();
        let emit = |ir: &str| emit_cached_object(target, ir.into(), BuildMode::Default);
        let first = emit(IR).unwrap();
        assert!(matches!(
            emit("define broken"),
            Err(BackendError::Codegen(_))
        ));
        assert_eq!(emit(IR).unwrap(), first);
    }
}
