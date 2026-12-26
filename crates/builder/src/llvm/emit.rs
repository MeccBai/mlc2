use super::BackendError;
use llvm_sys::{
    analysis::*, core::*, ir_reader::LLVMParseIRInContext2, prelude::*, target::*,
    target_machine::*,
};
use std::{
    ffi::{CStr, CString},
    path::Path,
    ptr,
};

pub(super) unsafe fn message(raw: *mut std::ffi::c_char) -> String {
    if raw.is_null() {
        return "LLVM returned no diagnostic".into();
    }
    unsafe {
        let text = CStr::from_ptr(raw).to_string_lossy().into_owned();
        LLVMDisposeMessage(raw);
        text
    }
}

struct Module {
    context: LLVMContextRef,
    module: LLVMModuleRef,
}
impl Drop for Module {
    fn drop(&mut self) {
        unsafe {
            if !self.module.is_null() {
                LLVMDisposeModule(self.module);
            }
            LLVMContextDispose(self.context);
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Pipeline {
    Native,
    O3,
    FullLto,
    PostLto,
}

pub(super) fn object(
    machine: LLVMTargetMachineRef,
    triplet: &CStr,
    ir: &[u8],
    output: &Path,
    pipeline: Pipeline,
) -> Result<(), BackendError> {
    objects(machine, triplet, [ir], output, pipeline)
}

pub(super) fn objects(
    machine: LLVMTargetMachineRef,
    triplet: &CStr,
    inputs: impl IntoIterator<Item = impl AsRef<[u8]>>,
    output: &Path,
    pipeline: Pipeline,
) -> Result<(), BackendError> {
    let path = output
        .to_str()
        .ok_or_else(|| BackendError::Config("LLVM output path must be UTF-8".into()))?;
    let mut path = CString::new(path)
        .map_err(|e| BackendError::Config(e.to_string()))?
        .into_bytes_with_nul();
    let module = prepare(machine, triplet, inputs, pipeline)?;
    unsafe {
        let mut error = ptr::null_mut();
        if pipeline == Pipeline::FullLto {
            if llvm_sys::bit_writer::LLVMWriteBitcodeToFile(module.module, path.as_ptr().cast())
                != 0
            {
                return Err(BackendError::Codegen(format!(
                    "Cannot write LLVM bitcode to {}",
                    output.display()
                )));
            }
            return Ok(());
        }
        if LLVMTargetMachineEmitToFile(
            machine,
            module.module,
            path.as_mut_ptr().cast(),
            LLVMCodeGenFileType::LLVMObjectFile,
            &mut error,
        ) != 0
        {
            return Err(BackendError::Codegen(message(error)));
        }
        Ok(())
    }
}

/// The memory and file paths must see identical parsing, verification, target
/// layout and optimization passes.
fn prepare(
    machine: LLVMTargetMachineRef,
    triplet: &CStr,
    inputs: impl IntoIterator<Item = impl AsRef<[u8]>>,
    pipeline: Pipeline,
) -> Result<Module, BackendError> {
    unsafe {
        let mut module = Module {
            context: LLVMContextCreate(),
            module: ptr::null_mut(),
        };
        for input in inputs {
            let ir = input.as_ref();
            let mut source = ptr::null_mut();
            let buffer = LLVMCreateMemoryBufferWithMemoryRangeCopy(
                ir.as_ptr().cast(),
                ir.len(),
                mlc_manifest::IR_BUFFER_NAME.as_ptr(),
            );
            let mut error = ptr::null_mut();
            let failed = LLVMParseIRInContext2(module.context, buffer, &mut source, &mut error);
            // InContext2 borrows the buffer, unlike the deprecated consuming API.
            LLVMDisposeMemoryBuffer(buffer);
            if failed != 0 {
                return Err(BackendError::Codegen(message(error)));
            }
            if module.module.is_null() {
                module.module = source;
            } else if llvm_sys::linker::LLVMLinkModules2(module.module, source) != 0 {
                return Err(BackendError::Codegen("LLVM module merge failed".into()));
            }
        }
        assert!(!module.module.is_null(), "empty code generation unit");
        LLVMSetTarget(module.module, triplet.as_ptr());
        let layout = LLVMCreateTargetDataLayout(machine);
        LLVMSetModuleDataLayout(module.module, layout);
        LLVMDisposeTargetData(layout);
        let mut error = ptr::null_mut();
        let invalid = LLVMVerifyModule(
            module.module,
            LLVMVerifierFailureAction::LLVMReturnStatusAction,
            &mut error,
        );
        let diagnostic = message(error);
        if invalid != 0 {
            return Err(BackendError::Codegen(diagnostic));
        }
        if pipeline != Pipeline::Native {
            use llvm_sys::transforms::pass_builder::*;
            let options = LLVMCreatePassBuilderOptions();
            let passes = match pipeline {
                Pipeline::FullLto => c"lto-pre-link<O3>",
                Pipeline::PostLto => {
                    c"cgscc(inline),function(instcombine<max-iterations=8>,simplifycfg),globaldce"
                }
                Pipeline::O3 => c"default<O3>",
                Pipeline::Native => unreachable!(),
            };
            let failure = LLVMRunPasses(module.module, passes.as_ptr(), machine, options);
            LLVMDisposePassBuilderOptions(options);
            if !failure.is_null() {
                let text = llvm_sys::error::LLVMGetErrorMessage(failure);
                let diagnostic = CStr::from_ptr(text).to_string_lossy().into_owned();
                llvm_sys::error::LLVMDisposeErrorMessage(text);
                return Err(BackendError::Codegen(diagnostic));
            }
        }
        Ok(module)
    }
}

struct Buffer(LLVMMemoryBufferRef);

impl Drop for Buffer {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { LLVMDisposeMemoryBuffer(self.0) };
        }
    }
}

pub(super) fn memory(
    machine: LLVMTargetMachineRef,
    triplet: &CStr,
    inputs: impl IntoIterator<Item = impl AsRef<[u8]>>,
    pipeline: Pipeline,
) -> Result<Vec<u8>, BackendError> {
    let module = prepare(machine, triplet, inputs, pipeline)?;
    unsafe {
        let mut buffer = Buffer(ptr::null_mut());
        if pipeline == Pipeline::FullLto {
            buffer.0 = llvm_sys::bit_writer::LLVMWriteBitcodeToMemoryBuffer(module.module);
        } else {
            let mut error = ptr::null_mut();
            if LLVMTargetMachineEmitToMemoryBuffer(
                machine,
                module.module,
                LLVMCodeGenFileType::LLVMObjectFile,
                &mut error,
                &mut buffer.0,
            ) != 0
            {
                return Err(BackendError::Codegen(message(error)));
            }
        }
        // LLVM owns this allocation. Copy it before the RAII guard releases it.
        Ok(std::slice::from_raw_parts(
            LLVMGetBufferStart(buffer.0).cast::<u8>(),
            LLVMGetBufferSize(buffer.0),
        )
        .to_vec())
    }
}
