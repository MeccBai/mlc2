//! Host ABI bridges. Requests contain offsets, never process pointers.
use super::*;
use mlc_codegen::func::ParameterMode;
use mlc_core::ast::{arena::FuncIndex, linear::ConstantData};
use std::fmt::Write;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Entry {
    pub symbol: String,
    pub result: Layout,
    args: Vec<Layout>,
}

fn align(n: usize) -> usize {
    n.next_multiple_of(16)
}

impl Entry {
    pub fn emit(
        id: FuncIndex,
        package: &PackageSymbolTable,
        ir: &mut String,
        platform: platform::HostOs,
    ) -> Result<Self, String> {
        let func = package.get_function(id, false);
        let abi = func.llvm_func(package).map_err(|e| e.to_string())?;
        let result = Layout::of(
            func.ret_type.ok_or("CTFE entry requires a result")?,
            package,
        )?;
        let symbol = format!(
            "__mlc_ctfe_{}",
            mlc_builder::artifacts::content_hash(abi.name().as_bytes())
        );
        writeln!(ir,"define {}void @{symbol}(ptr %out, ptr %callback, ptr %args) {{\nentry:\n  store ptr %callback, ptr @__mlc_ctfe_output_callback",platform.export_attribute()).unwrap();
        let mut args = vec![];
        let mut operands = vec![];
        for param in &abi.result().hidden {
            operands.push(format!("{param} %out"));
        }
        let mut offset = 0;
        for (i, mapping) in abi.params().iter().enumerate() {
            let layout = Layout::of(mapping.source, package)?;
            let [p] = mapping.lowered.as_slice() else {
                return Err("Unsupported CTFE ABI parameter".into());
            };
            writeln!(ir, "  %slot{i} = getelementptr i8, ptr %args, i64 {offset}").unwrap();
            layout.relocate(ir, offset);
            if p.mode == ParameterMode::Direct {
                writeln!(ir, "  %arg{i} = load {}, ptr %slot{i}, align 1", p.ty).unwrap();
                operands.push(format!("{} %arg{i}", p.ty));
            } else {
                operands.push(format!("{p} %slot{i}"));
            }
            offset += align(layout.size());
            args.push(layout);
        }
        let callee = IrValue::Global(abi.name().to_owned());
        let params = operands.join(", ");
        if abi.result().hidden.is_empty() {
            let ty = &abi.result().ty;
            writeln!(
                ir,
                "  %value = call {ty} {callee}({params})\n  store {ty} %value, ptr %out, align 1"
            )
            .unwrap();
        } else {
            writeln!(ir, "  call void {callee}({params})").unwrap();
        }
        ir.push_str("  ret void\n}\n");
        Ok(Self {
            symbol,
            result,
            args,
        })
    }

    pub fn pack(&self, values: &[ConstantData]) -> Result<Vec<u8>, String> {
        if values.len() != self.args.len() {
            return Err("CTFE argument count mismatch".into());
        }
        let mut bytes = vec![0; self.args.iter().map(|arg| align(arg.size())).sum()];
        let mut offset = 0;
        for (layout, value) in self.args.iter().zip(values) {
            layout.pack(value, &mut bytes, offset)?;
            offset += align(layout.size());
        }
        Ok(bytes)
    }
}
impl Layout {
    fn relocate(&self, ir: &mut String, at: usize) {
        match self {
            Self::String => {
                let bits = usize::BITS;
                writeln!(ir,"  %s{at} = getelementptr i8, ptr %args, i64 {at}\n  %off{at} = load i{bits}, ptr %s{at}, align 1\n  %text{at} = getelementptr i8, ptr %args, i{bits} %off{at}\n  store ptr %text{at}, ptr %s{at}, align 1").unwrap();
            }
            Self::Aggregate { fields, .. } => {
                for (offset, layout) in fields {
                    layout.relocate(ir, at + offset)
                }
            }
            _ => {}
        }
    }
    fn pack(&self, value: &ConstantData, bytes: &mut Vec<u8>, at: usize) -> Result<(), String> {
        let invalid = "Invalid CTFE argument for host layout";
        match (self, value) {
            (Self::Integer { size, boolean, .. }, ConstantData::Scalar(v)) => {
                let n = if *boolean {
                    match v.value.as_str() {
                        "true" | "1" => 1,
                        "false" | "0" => 0,
                        _ => return Err(invalid.into()),
                    }
                } else {
                    v.value.parse::<i128>().map_err(|_| invalid)?
                };
                let raw = n.to_ne_bytes();
                let start = if cfg!(target_endian = "little") {
                    0
                } else {
                    raw.len() - size
                };
                bytes[at..at + size].copy_from_slice(&raw[start..start + size]);
            }
            (Self::Float { size: 4 }, ConstantData::Scalar(v)) => bytes[at..at + 4]
                .copy_from_slice(&v.value.parse::<f32>().map_err(|_| invalid)?.to_ne_bytes()),
            (Self::Float { size: 8 }, ConstantData::Scalar(v)) => bytes[at..at + 8]
                .copy_from_slice(&v.value.parse::<f64>().map_err(|_| invalid)?.to_ne_bytes()),
            (Self::String, ConstantData::String(s)) => {
                let offset = bytes.len().to_ne_bytes();
                let len = at + offset.len();
                bytes[at..len].copy_from_slice(&offset);
                bytes[len..len + 8].copy_from_slice(&(s.len() as u64).to_ne_bytes());
                bytes.extend_from_slice(s.as_bytes());
                bytes.push(0);
            }
            (
                Self::Aggregate { fields, .. },
                ConstantData::Array { values, .. } | ConstantData::Unit { values, .. },
            ) if fields.len() == values.len() => {
                for ((offset, field), value) in fields.iter().zip(values) {
                    field.pack(value, bytes, at + offset)?
                }
            }
            _ => return Err(invalid.into()),
        }
        Ok(())
    }
}
pub(super) const OUTPUT: &str = "
@__mlc_ctfe_output_callback = linkonce_odr global ptr null
define internal void @__mlc_ctfe_output(ptr %text, i64 %len, i32 %newline) {
entry:
  %callback = load ptr, ptr @__mlc_ctfe_output_callback
  call void %callback(ptr %text, i64 %len, i32 %newline)
  ret void
}
";
