//! Shared memory intrinsics and immutable literal resources.
use super::{
    IrGenerator,
    instruction::{Instruction, IrValue, LlvmType, TypedValue},
};
use std::fmt::Write;
use std::{collections::HashMap, sync::LazyLock};

pub(super) static RUNTIME_DECLARATIONS: LazyLock<HashMap<&'static str, &'static str>> =
    LazyLock::new(|| {
        HashMap::from([
            ("malloc", "declare ptr @malloc(i{bits})"),
            ("calloc", "declare ptr @calloc(i{bits}, i{bits})"),
            ("free", "declare void @free(ptr)"),
            ("puts", "declare i32 @puts(ptr)"),
            ("exit", "declare void @exit(i32) noreturn"),
            ("abort", "declare void @abort() noreturn nounwind"),
        ])
    });

#[path = "memory_string_ops.rs"]
pub(super) mod string_ops;

pub(super) const TRAP: &str = "llvm.trap";
pub(super) const MEMSET: &str = "llvm.memset.p0.i64";
pub(super) const MEMCPY: &str = "llvm.memcpy.p0.p0.i64";

/// One deterministic numbering space per LLVM module, shared by its functions.
#[derive(Clone, Default)]
pub(super) struct StringPool(std::rc::Rc<std::cell::RefCell<HashMap<Vec<u8>, usize>>>);
impl StringPool {
    fn symbol(id: usize) -> String {
        format!(".mlc.str.{id}")
    }
    /// Preserve first use even when expression lowering reorders instructions.
    pub(super) fn drain_literals(&self) -> Vec<Vec<u8>> {
        let mut entries = self.0.borrow_mut();
        let mut literals = vec![Vec::new(); entries.len()];
        for (bytes, id) in entries.drain() {
            literals[id] = bytes;
        }
        literals
    }
    pub(super) fn intern(&self, literals: Vec<Vec<u8>>) -> HashMap<String, String> {
        let mut names = HashMap::new();
        for (id, bytes) in literals.into_iter().enumerate() {
            let local = Self::symbol(id);
            let canonical = self.name(&bytes);
            if local != canonical {
                names.insert(local, canonical);
            }
        }
        names
    }
    pub(super) fn name(&self, bytes: &[u8]) -> String {
        let mut entries = self.0.borrow_mut();
        let next = entries.len();
        let id = *entries.entry(bytes.to_vec()).or_insert(next);
        Self::symbol(id)
    }
    pub(super) fn len(&self) -> usize {
        self.0.borrow().len()
    }
    pub(super) fn truncate(&self, length: usize) {
        self.0.borrow_mut().retain(|_, id| *id < length);
    }
}
fn typed(ty: LlvmType, value: IrValue) -> TypedValue {
    TypedValue { ty, value }
}
pub(super) fn zero(destination: IrValue, size: usize) -> Instruction {
    intrinsic(
        MEMSET,
        vec![
            typed(LlvmType::Ptr, destination),
            typed(LlvmType::Int(8), IrValue::Integer(0)),
            typed(LlvmType::Int(64), IrValue::Integer(size as i128)),
            typed(LlvmType::Int(1), IrValue::Bool(false)),
        ],
    )
}
pub(super) fn copy(destination: IrValue, source: IrValue, size: usize) -> Instruction {
    intrinsic(
        MEMCPY,
        vec![
            typed(LlvmType::Ptr, destination),
            typed(LlvmType::Ptr, source),
            typed(LlvmType::Int(64), IrValue::Integer(size as i128)),
            typed(LlvmType::Int(1), IrValue::Bool(false)),
        ],
    )
}
fn intrinsic(name: &str, args: Vec<TypedValue>) -> Instruction {
    Instruction::Call {
        target: None,
        func: IrValue::Global(name.into()),
        return_type: LlvmType::Void,
        args,
        variadic_params: None,
    }
}
impl IrGenerator {
    pub(super) fn add_resources(
        &mut self,
        resources: &[Instruction],
        intrinsics: &[String],
        package: &crate::ast::symbols::PackageSymbolTable,
    ) {
        for resource in resources {
            let Instruction::StringConstant { name, .. } = resource else {
                unreachable!()
            };
            if self.remember_symbol(format!("literal::{name}")) {
                writeln!(self.header, "{resource}").expect("String write");
            }
        }
        for name in intrinsics {
            if let Some((definition, needs_trap)) = string_ops::definition(name) {
                if needs_trap && self.remember_symbol(format!("intrinsic::{TRAP}")) {
                    writeln!(self.header, "declare void @llvm.trap()").unwrap();
                }
                if self.remember_symbol(format!("intrinsic::{name}")) {
                    self.header.push_str(definition);
                }
                continue;
            }
            if name == "__mlc_write_stderr" {
                if self.remember_symbol(name.clone()) {
                    let bits = mlc_type::Lookup::target_layout(package).ptr_size * 8;
                    let (write, count_bits, result_bits) = if self.coff {
                        ("_write", 32, 32)
                    } else {
                        ("write", bits, bits)
                    };
                    if self.remember_symbol(write.into()) {
                        writeln!(
                            self.header,
                            "declare i{result_bits} @{write}(i32, ptr, i{count_bits})"
                        )
                        .unwrap();
                    }
                    let cast = if count_bits == 64 {
                        "%count = add i64 %chunk, 0".into()
                    } else {
                        format!("%count = trunc i64 %chunk to i{count_bits}")
                    };
                    let extend = if result_bits == 64 {
                        "%advance = add i64 %written, 0".into()
                    } else {
                        format!("%advance = sext i{result_bits} %written to i64")
                    };
                    writeln!(self.header,"define internal void @__mlc_write_stderr(ptr %data, i64 %length) {{\nentry:\n  br label %loop\nloop:\n  %offset = phi i64 [0, %entry], [%next, %progress]\n  %done = icmp uge i64 %offset, %length\n  br i1 %done, label %return, label %write\nwrite:\n  %remaining = sub i64 %length, %offset\n  %large = icmp ugt i64 %remaining, 1048576\n  %chunk = select i1 %large, i64 1048576, i64 %remaining\n  {cast}\n  %pointer = getelementptr i8, ptr %data, i64 %offset\n  %written = call i{result_bits} @{write}(i32 2, ptr %pointer, i{count_bits} %count)\n  %failed = icmp sle i{result_bits} %written, 0\n  br i1 %failed, label %return, label %progress\nprogress:\n  {extend}\n  %next = add i64 %offset, %advance\n  br label %loop\nreturn:\n  ret void\n}}").unwrap();
                }
                continue;
            }
            if let Some(template) = RUNTIME_DECLARATIONS.get(name.as_str()) {
                if self.remember_symbol(name.clone()) {
                    let bits = mlc_type::Lookup::target_layout(package).ptr_size * 8;
                    let declaration = template.replace("{bits}", &bits.to_string());
                    let start = self.defines.len();
                    writeln!(self.defines, "{declaration}").expect("String write");
                    self.declarations
                        .push((name.clone(), start..self.defines.len()));
                }
                continue;
            }
            if self.remember_symbol(format!("intrinsic::{name}")) {
                if let Some((_, bits)) = name.split_once(".with.overflow.i") {
                    writeln!(
                        self.header,
                        "declare {{ i{bits}, i1 }} @{name}(i{bits}, i{bits})"
                    )
                    .unwrap();
                    continue;
                }
                let signature = match name.as_str() {
                    TRAP => "",
                    MEMSET => "ptr, i8, i64, i1 immarg",
                    MEMCPY => "ptr, ptr, i64, i1 immarg",
                    _ => super::error::fail("Unknown memory intrinsic"),
                };
                writeln!(
                    self.header,
                    "declare void {}({signature})",
                    IrValue::Global(name.clone())
                )
                .expect("String write");
            }
        }
    }
}
