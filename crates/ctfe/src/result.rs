//! Host-local binary results. Emit only live fields, never padding or pointers.
//! Both sides use the same host byte order, including for cross compilation.
use super::Layout;
use std::fmt::Write;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) enum Value {
    String(String),
    Array(Vec<Value>),
}

impl Value {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_array(&self) -> Option<&[Self]> {
        match self {
            Self::Array(a) => Some(a),
            _ => None,
        }
    }
}

impl Layout {
    pub(super) fn emit_result(&self, ir: &mut String, ptr: &str, next: &mut usize) {
        let i = *next;
        *next += 1;
        match self {
            Self::Integer { size, .. } | Self::Float { size } => {
                writeln!(
                    ir,
                    "  call void %write(ptr %context, ptr {ptr}, i64 {size})"
                )
                .unwrap();
            }
            Self::String {
                data_offset,
                length_offset,
                ..
            } => {
                writeln!(
                    ir,
                    "  %lenp{i} = getelementptr i8, ptr {ptr}, i64 {length_offset}
  %datap{i} = getelementptr i8, ptr {ptr}, i64 {data_offset}
  %len{i} = load i64, ptr %lenp{i}, align 1
  %data{i} = load ptr, ptr %datap{i}, align 1
  call void %write(ptr %context, ptr %lenp{i}, i64 8)
  call void %write(ptr %context, ptr %data{i}, i64 %len{i})"
                )
                .unwrap();
            }
            Self::Aggregate { fields, .. } => {
                for (j, (offset, field)) in fields.iter().enumerate() {
                    let name = format!("%field{i}_{j}");
                    writeln!(ir, "  {name} = getelementptr i8, ptr {ptr}, i64 {offset}").unwrap();
                    field.emit_result(ir, &name, next);
                }
            }
            Self::Array {
                length,
                stride,
                element,
                ..
            } => {
                if *length == 0 {
                    return;
                }
                if matches!(**element, Self::Integer { .. } | Self::Float { .. })
                    && *stride == element.size()
                {
                    writeln!(
                        ir,
                        "  call void %write(ptr %context, ptr {ptr}, i64 {})",
                        length * stride
                    )
                    .unwrap();
                    return;
                }
                // Keep IR size independent of the length, including nested arrays.
                writeln!(
                    ir,
                    "  br label %start{i}
start{i}:
  br label %loop{i}
loop{i}:
  %index{i} = phi i64 [0, %start{i}], [%next{i}, %step{i}]
  %offset{i} = mul i64 %index{i}, {stride}
  %element{i} = getelementptr i8, ptr {ptr}, i64 %offset{i}"
                )
                .unwrap();
                element.emit_result(ir, &format!("%element{i}"), next);
                writeln!(
                    ir,
                    "  br label %step{i}
step{i}:
  %next{i} = add i64 %index{i}, 1
  %done{i} = icmp eq i64 %next{i}, {length}
  br i1 %done{i}, label %end{i}, label %loop{i}
end{i}:"
                )
                .unwrap();
            }
        }
    }

    pub(super) fn decode(&self, mut bytes: &[u8]) -> Option<Value> {
        let result = self.read(&mut bytes)?;
        bytes.is_empty().then_some(result)
    }

    fn read(&self, input: &mut &[u8]) -> Option<Value> {
        fn take<'a>(input: &mut &'a [u8], len: usize) -> Option<&'a [u8]> {
            let (value, rest) = input.split_at_checked(len)?;
            *input = rest;
            Some(value)
        }
        Some(match self {
            Self::Integer {
                size,
                signed,
                boolean,
            } => {
                let bytes = take(input, *size)?;
                let mut raw = [0u8; 16];
                #[cfg(target_endian = "little")]
                raw[..*size].copy_from_slice(bytes);
                #[cfg(target_endian = "big")]
                raw[16 - size..].copy_from_slice(bytes);
                let n = u128::from_ne_bytes(raw);
                Value::String(if *boolean {
                    (n & 1 != 0).to_string()
                } else if *signed {
                    let shift = 128 - size * 8;
                    ((n << shift) as i128 >> shift).to_string()
                } else {
                    n.to_string()
                })
            }
            Self::Float { size: 4 } => Value::String(
                (f32::from_ne_bytes(take(input, 4)?.try_into().ok()?) as f64).to_string(),
            ),
            Self::Float { size: 8 } => {
                Value::String(f64::from_ne_bytes(take(input, 8)?.try_into().ok()?).to_string())
            }
            Self::Float { .. } => return None,
            Self::String { .. } => {
                let len = u64::from_ne_bytes(take(input, 8)?.try_into().ok()?);
                Value::String(
                    std::str::from_utf8(take(input, len.try_into().ok()?)?)
                        .ok()?
                        .into(),
                )
            }
            Self::Array {
                length, element, ..
            } => Value::Array(
                (0..*length)
                    .map(|_| element.read(input))
                    .collect::<Option<_>>()?,
            ),
            Self::Aggregate { fields, .. } => Value::Array(
                fields
                    .iter()
                    .map(|(_, field)| field.read(input))
                    .collect::<Option<_>>()?,
            ),
        })
    }
}

#[test]
fn strings_require_complete_payloads_and_no_trailing_bytes() {
    let layout = Layout::String {
        size: 16,
        data_offset: 0,
        length_offset: 8,
    };
    let mut bytes = 3u64.to_ne_bytes().to_vec();
    assert!(layout.decode(&bytes).is_none());
    bytes.extend_from_slice(b"a\0b");
    assert_eq!(layout.decode(&bytes).unwrap().as_str(), Some("a\0b"));
    bytes.push(0);
    assert!(layout.decode(&bytes).is_none());
}
pub(super) fn checked_execution(
    mut run: impl FnMut() -> Result<(Vec<u8>, Vec<u8>), String>,
    decode: impl Fn(&[u8]) -> Option<Value>,
) -> Result<(Vec<u8>, Vec<u8>, Value), String> {
    for _ in 0..2 {
        let (bytes, log) = run()?;
        if let Some(value) = decode(&bytes) {
            return Ok((bytes, log, value));
        }
    }
    Err("Invalid CTFE result after retry".into())
}

#[test]
fn retries_malformed_result_once() {
    let layout = Layout::Integer {
        size: 1,
        signed: false,
        boolean: false,
    };
    let mut responses = [(vec![], vec![]), (vec![42], vec![1])].into_iter();
    let (_, log, value) =
        checked_execution(|| Ok(responses.next().unwrap()), |b| layout.decode(b)).unwrap();
    assert_eq!(value.as_str(), Some("42"));
    assert_eq!(log, vec![1]);
}
