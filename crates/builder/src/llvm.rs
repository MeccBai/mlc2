mod codeview;
mod config;
mod emit;
mod error;
mod link;
mod partition;
mod target;
mod worker;
pub use worker::emit_cached_object;
pub(crate) use worker::emit_group;

/// Keep small modules intact and choose a stable layout independent of -j.
pub fn codegen_units(ir: &str) -> Option<Vec<String>> {
    const UNIT_BYTES: usize = 1024 * 1024;
    if ir.len() < UNIT_BYTES {
        return None;
    }
    partition::split(ir, ir.len().div_ceil(UNIT_BYTES).clamp(2, 32))
}

pub use config::BackendConfig;
pub use error::{BackendError, DiagnosticLine, DiagnosticSeverity, LinkDiagnostic};
/// Cache identity for the IR and machine-code optimization pipeline.
pub const OPTIMIZATION_PIPELINE: &str = "llvm-o3-release-full-lto-late-inline-v4";
use llvm_sys::target_machine::*;
use mlc_manifest as manifest;
use std::{
    ffi::{CString, OsString},
    path::Path,
};

/// Owns one target machine; modules and contexts are isolated per emit operation.
pub struct IrCompiler {
    config: BackendConfig,
    triplet: CString,
    machine: LLVMTargetMachineRef,
    optimize_ir: bool,
}

impl IrCompiler {
    pub fn init(triplet: &str) -> Result<Self, BackendError> {
        Self::with_config(triplet, BackendConfig::current()?)
    }

    pub fn with_config(triplet: &str, config: BackendConfig) -> Result<Self, BackendError> {
        Self::with_level(triplet, config, LLVMCodeGenOptLevel::LLVMCodeGenLevelNone)
    }

    pub fn with_optimization(triplet: &str, optimize: bool) -> Result<Self, BackendError> {
        Self::with_level(
            triplet,
            BackendConfig::current()?,
            if optimize {
                LLVMCodeGenOptLevel::LLVMCodeGenLevelAggressive
            } else {
                LLVMCodeGenOptLevel::LLVMCodeGenLevelNone
            },
        )
    }

    fn with_level(
        triplet: &str,
        config: BackendConfig,
        level: LLVMCodeGenOptLevel,
    ) -> Result<Self, BackendError> {
        Self::with_relocation(triplet, config, level, LLVMRelocMode::LLVMRelocDefault)
    }
    fn with_relocation(
        triplet: &str,
        config: BackendConfig,
        level: LLVMCodeGenOptLevel,
        relocation: LLVMRelocMode,
    ) -> Result<Self, BackendError> {
        Self::with_cpu(triplet, config, level, relocation, c"generic")
    }

    pub fn for_embedded(triplet: &str, cpu: &str, optimize: bool) -> Result<Self, BackendError> {
        let cpu = CString::new(cpu).map_err(|e| BackendError::Config(e.to_string()))?;
        Self::with_cpu(
            triplet,
            BackendConfig::current()?,
            if optimize {
                LLVMCodeGenOptLevel::LLVMCodeGenLevelAggressive
            } else {
                LLVMCodeGenOptLevel::LLVMCodeGenLevelNone
            },
            LLVMRelocMode::LLVMRelocStatic,
            &cpu,
        )
    }

    fn with_cpu(
        triplet: &str,
        config: BackendConfig,
        level: LLVMCodeGenOptLevel,
        relocation: LLVMRelocMode,
        cpu: &std::ffi::CStr,
    ) -> Result<Self, BackendError> {
        target::initialize(triplet)?;
        let triplet = CString::new(triplet).map_err(|e| BackendError::Config(e.to_string()))?;
        let mut target = std::ptr::null_mut();
        let mut message = std::ptr::null_mut();
        unsafe {
            if LLVMGetTargetFromTriple(triplet.as_ptr(), &mut target, &mut message) != 0 {
                return Err(BackendError::Target(emit::message(message)));
            }
            let machine = LLVMCreateTargetMachine(
                target,
                triplet.as_ptr(),
                cpu.as_ptr(),
                c"".as_ptr(),
                level,
                relocation,
                LLVMCodeModel::LLVMCodeModelDefault,
            );
            if machine.is_null() {
                return Err(BackendError::Target(
                    "could not create target machine".into(),
                ));
            }
            Ok(Self {
                config,
                triplet,
                machine,
                optimize_ir: matches!(level, LLVMCodeGenOptLevel::LLVMCodeGenLevelAggressive),
            })
        }
    }

    pub fn target_layout(&self) -> mlc_semantic::ast::config::TargetLayout {
        unsafe {
            let data = llvm_sys::target_machine::LLVMCreateTargetDataLayout(self.machine);
            let context = llvm_sys::core::LLVMContextCreate();
            let pointer = llvm_sys::core::LLVMPointerTypeInContext(context, 0);
            let layout = mlc_semantic::ast::config::TargetLayout {
                ptr_size: llvm_sys::target::LLVMPointerSize(data) as usize,
                ptr_align: llvm_sys::target::LLVMABIAlignmentOfType(data, pointer) as usize,
            };
            llvm_sys::core::LLVMContextDispose(context);
            llvm_sys::target::LLVMDisposeTargetData(data);
            layout
        }
    }

    pub fn with_o3(triplet: &str) -> Result<Self, BackendError> {
        Self::with_relocation(
            triplet,
            BackendConfig::current()?,
            LLVMCodeGenOptLevel::LLVMCodeGenLevelAggressive,
            LLVMRelocMode::LLVMRelocPIC,
        )
    }
    pub fn emit_o3(&self, ir: String, output: &Path) -> Result<(), BackendError> {
        emit::object(
            self.machine,
            &self.triplet,
            ir.as_bytes(),
            output,
            emit::Pipeline::O3,
        )
    }

    /// COFF LLD can emit the optimized linked module but cannot customize its pass pipeline.
    pub fn emit_post_lto(&self, bitcode: &[u8], output: &Path) -> Result<(), BackendError> {
        emit::object(
            self.machine,
            &self.triplet,
            bitcode,
            output,
            emit::Pipeline::PostLto,
        )
    }

    pub fn config(&self) -> &BackendConfig {
        &self.config
    }

    /// Link the IR in one LLVM context before running the target pipeline.
    pub fn emit_combined(
        &self,
        modules: impl IntoIterator<Item = String>,
        output: &Path,
        mode: crate::project::BuildMode,
    ) -> Result<(), BackendError> {
        emit::objects(
            self.machine,
            &self.triplet,
            modules,
            output,
            self.pipeline(mode),
        )
    }

    fn pipeline(&self, mode: crate::project::BuildMode) -> emit::Pipeline {
        if mode == crate::project::BuildMode::Release {
            emit::Pipeline::FullLto
        } else if self.optimize_ir {
            emit::Pipeline::O3
        } else {
            emit::Pipeline::Native
        }
    }

    fn needs_codeview(&self, ir: &str) -> bool {
        ir.contains("!llvm.dbg.cu")
            && self
                .triplet
                .to_bytes()
                .windows(7)
                .any(|bytes| bytes == b"windows")
    }

    pub fn emit_target(
        &self,
        ir: String,
        output: &Path,
        mode: crate::project::BuildMode,
    ) -> Result<(), BackendError> {
        let pipeline = self.pipeline(mode);
        emit::object(self.machine, &self.triplet, ir.as_bytes(), output, pipeline)?;
        if pipeline != emit::Pipeline::FullLto && self.needs_codeview(&ir) {
            codeview::preserve_step_over(output).map_err(BackendError::Codegen)?;
        }
        Ok(())
    }

    pub fn emit(&self, ir: String, output: &Path) -> Result<(), BackendError> {
        self.emit_target(ir, output, crate::project::BuildMode::Default)
    }

    /// Arguments include objects, output path, SDK libraries and any linker script.
    pub fn link(&self, arguments: &[OsString]) -> Result<LinkDiagnostic, BackendError> {
        let triple = self.triplet.to_bytes();
        let abi = if triple.ends_with(b"-windows-msvc") {
            manifest::Abi::Msvc
        } else if triple.ends_with(b"-darwin") {
            manifest::Abi::Darwin
        } else {
            manifest::Abi::Gnu
        };
        let windows = abi == manifest::Abi::Msvc;
        let program = self
            .config
            .executable
            .parent()
            .ok_or_else(|| BackendError::Config("executable has no parent directory".into()))?
            .join(manifest::TOOLS_DIR)
            .join(format!("{}{}", abi.linker(), manifest::EXE_SUFFIX));
        let runtime = self.config.runtimes.join(
            self.triplet
                .to_str()
                .map_err(|e| BackendError::Config(e.to_string()))?,
        );
        let mut args = vec![if windows {
            OsString::from(format!("/libpath:{}", runtime.display()))
        } else {
            OsString::from("-L")
        }];
        if !windows {
            args.push(runtime.as_os_str().to_owned());
        }
        args.extend_from_slice(arguments);
        link::link(&program, &args)
    }
}

impl Drop for IrCompiler {
    fn drop(&mut self) {
        unsafe {
            LLVMDisposeTargetMachine(self.machine);
        }
    }
}

#[cfg(test)]
mod tests;
