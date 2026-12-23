//! Host ABI bridges. Requests contain offsets, never process pointers.
use super::*;
use mlc_codegen::func::ParameterMode;
use mlc_semantic::ast::{arena::FuncIndex, linear::ConstantData};
use std::fmt::Write;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Entry {
    signature: contract::Signature,
    #[serde(rename = "binary_entry")]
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
            "__mlc_ctfe_binary_{}",
            mlc_builder::artifacts::content_hash(abi.name().as_bytes())
        );
        writeln!(ir,"define {}void @{symbol}(ptr %out, ptr %callback, ptr %args, i64 %args_len, ptr %write, ptr %context) {{\nentry:\n  store ptr %callback, ptr @__mlc_ctfe_output_callback",platform.export_attribute()).unwrap();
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
        result.emit_result(ir, "%out", &mut 0);
        ir.push_str("  ret void\n}\n");
        Ok(Self {
            signature: contract::Signature::of(func, package)?,
            symbol,
            result,
            args,
        })
    }

    pub fn validate(&self, expected: &contract::Signature) -> Result<(), String> {
        self.signature.validate(expected)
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
    fn needs_relocation(&self) -> bool {
        match self {
            Self::String { .. } => true,
            Self::Array {
                element, length, ..
            } => *length != 0 && element.needs_relocation(),
            Self::Aggregate { fields, .. } => {
                fields.iter().any(|(_, field)| field.needs_relocation())
            }
            _ => false,
        }
    }
    fn relocate(&self, ir: &mut String, at: usize) {
        match self {
            Self::String { data_offset, .. } => {
                let at = at + data_offset;
                let bits = usize::BITS;
                writeln!(ir,"  %s{at} = getelementptr i8, ptr %args, i64 {at}\n  %off{at} = load i{bits}, ptr %s{at}, align 1\n  %text{at} = getelementptr i8, ptr %args, i{bits} %off{at}\n  store ptr %text{at}, ptr %s{at}, align 1").unwrap();
            }
            Self::Array {
                length,
                stride,
                element,
                ..
            } if element.needs_relocation() => {
                for i in 0..*length {
                    element.relocate(ir, at + i * stride)
                }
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
            (
                Self::Integer {
                    size,
                    boolean,
                    signed,
                },
                ConstantData::Scalar(v),
            ) => {
                let n = if *boolean {
                    match v.value.as_str() {
                        "true" | "1" => 1,
                        "false" | "0" => 0,
                        _ => return Err(invalid.into()),
                    }
                } else {
                    v.value.parse::<i128>().map_err(|_| invalid)?
                };
                if !contract::fits_integer(n, size * 8, *signed) {
                    return Err(invalid.into());
                }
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
            (
                Self::String {
                    data_offset,
                    length_offset,
                    ..
                },
                ConstantData::String(s),
            ) => {
                let offset = bytes.len().to_ne_bytes();
                let len = at + length_offset;
                let data = at + data_offset;
                bytes[data..data + offset.len()].copy_from_slice(&offset);
                bytes[len..len + 8].copy_from_slice(&(s.len() as u64).to_ne_bytes());
                bytes.extend_from_slice(s.as_bytes());
                bytes.push(0);
            }
            (
                Self::Array {
                    length,
                    stride,
                    element,
                    ..
                },
                ConstantData::Array { values, .. },
            ) if values.len() == *length => {
                for (i, value) in values.iter().enumerate() {
                    element.pack(value, bytes, at + i * stride)?
                }
            }
            (Self::Aggregate { fields, .. }, ConstantData::Unit { values, .. })
                if fields.len() == values.len() =>
            {
                for ((offset, field), value) in fields.iter().zip(values) {
                    field.pack(value, bytes, at + offset)?
                }
            }
            _ => return Err(invalid.into()),
        }
        Ok(())
    }
}
// The entry and its dependencies share one zero-initialized callback slot.
// COFF needs coalescing even when the dependency only reads the callback.
pub(super) const OUTPUT: &str = "
@__mlc_ctfe_output_callback = common global ptr null
define internal void @__mlc_ctfe_output(ptr %text, i64 %len, i32 %newline) {
entry:
  %callback = load ptr, ptr @__mlc_ctfe_output_callback
  call void %callback(ptr %text, i64 %len, i32 %newline)
  ret void
}
";

#[cfg(test)]
#[test]
fn padded_string_array_uses_field_offsets_and_stride() {
    let layout = Layout::Array {
        size: 64,
        stride: 32,
        length: 2,
        element: Box::new(Layout::String {
            size: 24,
            data_offset: 0,
            length_offset: 16,
        }),
    };
    let value = ConstantData::Array {
        ty: TypeIndex::empty(),
        values: vec![
            ConstantData::String("a".into()),
            ConstantData::String("bc".into()),
        ],
    };
    let mut bytes = vec![0; layout.size()];
    layout.pack(&value, &mut bytes, 0).unwrap();
    assert_eq!(&bytes[16..24], &1u64.to_ne_bytes());
    assert_eq!(&bytes[48..56], &2u64.to_ne_bytes());
    assert_eq!(&bytes[32..32 + size_of::<usize>()], &66usize.to_ne_bytes());
    assert_eq!(&bytes[64..], b"a\0bc\0");
    let mut ir = String::new();
    layout.relocate(&mut ir, 0);
    assert!(ir.contains("%off32 = load"));
    assert_eq!(ir.matches("store ptr").count(), 2);
}
