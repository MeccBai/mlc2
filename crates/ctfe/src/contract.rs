//! A portable call contract. Only the host bridge knows ABI sizes and offsets.
use super::*;
use mlc_semantic::ast::function::FuncSymbol;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(super) struct Signature {
    params: Vec<Shape>,
    result: Shape,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
enum Shape {
    Bool,
    Integer {
        bits: usize,
        signed: bool,
    },
    Float(usize),
    Str,
    Qualified {
        immut: bool,
        base: Box<Shape>,
    },
    Array {
        length: usize,
        element: Box<Shape>,
    },
    Unit {
        name: String,
        fields: Vec<(String, Shape)>,
    },
    Enum {
        name: String,
        underlying: Box<Shape>,
        variants: Vec<(String, Value)>,
    },
}

impl Signature {
    pub fn of(func: &FuncSymbol, types: &(impl TypeLookup + ?Sized)) -> Result<Self, String> {
        Ok(Self {
            params: func
                .params
                .iter()
                .map(|(ty, _)| Shape::of(*ty, types))
                .collect::<Result<_, _>>()?,
            result: Shape::of(func.ret_type.ok_or("CTFE entry requires a result")?, types)?,
        })
    }

    pub fn validate(&self, expected: &Self) -> Result<(), String> {
        if self.params.len() != expected.params.len() {
            return Err(format!(
                "CTFE signature mismatch: expected {} parameters, host has {}",
                expected.params.len(),
                self.params.len()
            ));
        }
        for (i, (host, target)) in self.params.iter().zip(&expected.params).enumerate() {
            if let Some(reason) = host.difference(target) {
                return Err(format!(
                    "CTFE signature mismatch for parameter {}: {reason}",
                    i + 1
                ));
            }
        }
        if let Some(reason) = self.result.difference(&expected.result) {
            return Err(format!("CTFE signature mismatch for result: {reason}"));
        }
        Ok(())
    }

    pub fn validate_result(&self, value: &Value) -> Result<(), String> {
        if self.result.accepts(value) {
            Ok(())
        } else {
            Err("CTFE result does not match its declared type".into())
        }
    }
}

pub(super) fn fits_integer(n: i128, bits: usize, signed: bool) -> bool {
    let limit = 1i128 << (bits - usize::from(signed));
    n < limit && n >= if signed { -limit } else { 0 }
}

// The enum's underlying shape already provides the type. Session-local
// TypeIndex values cannot be stored in the host artifact.
fn payload(value: &ast::linear::ConstantData) -> Value {
    use ast::linear::ConstantData;
    match value {
        ConstantData::Scalar(v) => Value::String(v.value.clone()),
        ConstantData::String(s) | ConstantData::StringPointer(s) => Value::String(s.clone()),
        ConstantData::Array { values, .. } | ConstantData::Unit { values, .. } => {
            Value::Array(values.iter().map(payload).collect())
        }
    }
}

impl Shape {
    fn of(ty: TypeIndex, types: &(impl TypeLookup + ?Sized)) -> Result<Self, String> {
        Ok(match types.get_type(ty) {
            CompileType::Qualified { base, immut } => Self::Qualified {
                immut: *immut,
                base: Box::new(Self::of(*base, types)?),
            },
            CompileType::Base(base) => match base.data_type() {
                DataType::Boolean => Self::Bool,
                DataType::Integer => Self::Integer {
                    bits: base.bits(),
                    signed: base.signed(),
                },
                DataType::Float => Self::Float(base.bits()),
            },
            CompileType::Str => Self::Str,
            CompileType::List(list) => Self::Array {
                length: list.length,
                element: Box::new(Self::of(list.element_type, types)?),
            },
            CompileType::Unit(unit) if unit.variant.is_none() => Self::Unit {
                name: unit.name.clone(),
                fields: unit
                    .members
                    .iter()
                    .map(|m| Ok((m.name.clone(), Self::of(m.member_type, types)?)))
                    .collect::<Result<_, String>>()?,
            },
            CompileType::Enum(e) => Self::Enum {
                name: e.name.clone(),
                underlying: Box::new(Self::of(e.underlying, types)?),
                variants: e
                    .variants
                    .iter()
                    .cloned()
                    .zip(e.values.iter().map(payload))
                    .collect(),
            },
            _ => return Err("CTFE signature mismatch: unsupported boundary type".into()),
        })
    }

    fn label(&self) -> String {
        match self {
            Self::Bool => "bool".into(),
            Self::Integer { bits, signed } => format!("{}{bits}", if *signed { "i" } else { "u" }),
            Self::Float(bits) => format!("f{bits}"),
            Self::Str => "str".into(),
            Self::Qualified { base, immut } => {
                format!("{} {}", if *immut { "val" } else { "mut" }, base.label())
            }
            Self::Array { length, element } => format!("[{}:{length}]", element.label()),
            Self::Unit { name, .. } => format!("unit {name}"),
            Self::Enum { name, .. } => format!("enum {name}"),
        }
    }

    fn difference(&self, target: &Self) -> Option<String> {
        match (self, target) {
            (
                Self::Qualified { immut: a, base },
                Self::Qualified {
                    immut: b,
                    base: expected,
                },
            ) if a == b => base.difference(expected),
            (
                Self::Array { length: a, element },
                Self::Array {
                    length: b,
                    element: expected,
                },
            ) if a == b => element
                .difference(expected)
                .map(|reason| format!("array element: {reason}")),
            (
                Self::Unit { name, fields },
                Self::Unit {
                    name: other,
                    fields: expected,
                },
            ) if name == other => {
                if fields.len() != expected.len() {
                    return Some(format!(
                        "{name} expects {} fields, host has {}",
                        expected.len(),
                        fields.len()
                    ));
                }
                for ((field, ty), (key, want)) in fields.iter().zip(expected) {
                    if field != key {
                        return Some(format!("{name} expects field {key}, host has {field}"));
                    }
                    if let Some(reason) = ty.difference(want) {
                        return Some(format!("{name}.{key}: {reason}"));
                    }
                }
                None
            }
            (
                Self::Enum {
                    name,
                    underlying,
                    variants,
                },
                Self::Enum {
                    name: other,
                    underlying: base,
                    variants: expected,
                },
            ) if name == other => {
                if let Some(reason) = underlying.difference(base) {
                    return Some(format!("{name} underlying type: {reason}"));
                }
                if variants.len() != expected.len() {
                    return Some(format!(
                        "{name} expects {} variants, host has {}",
                        expected.len(),
                        variants.len()
                    ));
                }
                for ((variant, value), (key, want)) in variants.iter().zip(expected) {
                    if variant != key {
                        return Some(format!("{name} expects variant {key}, host has {variant}"));
                    }
                    if value != want {
                        return Some(format!("{name}::{key} has a different host value"));
                    }
                }
                None
            }
            _ if self == target => None,
            _ => Some(format!(
                "expected {}, host has {}",
                target.label(),
                self.label()
            )),
        }
    }

    fn accepts(&self, value: &Value) -> bool {
        match self {
            Self::Qualified { base, .. }
            | Self::Enum {
                underlying: base, ..
            } => base.accepts(value),
            Self::Str => value.as_str().is_some(),
            Self::Bool => matches!(value.as_str(), Some("true" | "false")),
            Self::Integer { bits, signed } => value
                .as_str()
                .and_then(|s| s.parse::<i128>().ok())
                .is_some_and(|n| fits_integer(n, *bits, *signed)),
            Self::Float(bits) => value
                .as_str()
                .and_then(|s| s.parse::<f64>().ok())
                .is_some_and(|f| *bits == 64 || !f.is_finite() || (f as f32).is_finite()),
            Self::Array { length, element } => value
                .as_array()
                .is_some_and(|v| v.len() == *length && v.iter().all(|x| element.accepts(x))),
            Self::Unit { fields, .. } => value.as_array().is_some_and(|v| {
                v.len() == fields.len()
                    && fields.iter().zip(v).all(|((_, field), x)| field.accepts(x))
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn byte() -> Shape {
        Shape::Integer {
            bits: 8,
            signed: false,
        }
    }

    #[test]
    fn qualifiers_are_part_of_the_contract() {
        let mut host = Signature {
            params: vec![Shape::Str],
            result: byte(),
        };
        let target = host.clone();
        host.params[0] = Shape::Qualified {
            immut: false,
            base: Box::new(Shape::Str),
        };
        assert!(host.validate(&target).unwrap_err().contains("parameter 1"));
        host.params[0] = Shape::Str;
        host.result = Shape::Qualified {
            immut: true,
            base: Box::new(byte()),
        };
        assert!(host.validate(&target).unwrap_err().contains("result"));
        assert!(host.validate(&host).is_ok());
    }

    #[test]
    fn result_shape_checks_nested_lengths_and_ranges() {
        let result = Shape::Unit {
            name: "data::Packet".into(),
            fields: vec![(
                "bytes".into(),
                Shape::Array {
                    length: 2,
                    element: Box::new(byte()),
                },
            )],
        };
        let row = |items: &[&str]| {
            Value::Array(items.iter().map(|s| Value::String((*s).into())).collect())
        };
        let packet = |items: &[&str]| Value::Array(vec![row(items)]);
        assert!(result.accepts(&packet(&["0", "255"])));
        for invalid in [
            Value::Array(vec![]),
            Value::Array(vec![row(&["0", "1"]), row(&[])]),
            packet(&["0"]),
            packet(&["0", "1", "2"]),
            packet(&["-1", "0"]),
            packet(&["0", "256"]),
            Value::Array(vec![Value::Array(vec![
                Value::String("0".into()),
                row(&[]),
            ])]),
        ] {
            assert!(!result.accepts(&invalid), "{invalid:?}");
        }
    }
    #[test]
    fn integer_limits_match_the_transmitted_width() {
        for bits in [8, 16, 32, 64] {
            for signed in [true, false] {
                let (low, high) = if signed {
                    let half = 1i128 << (bits - 1);
                    (-half, half - 1)
                } else {
                    (0, (1i128 << bits) - 1)
                };
                assert!(fits_integer(low, bits, signed));
                assert!(fits_integer(high, bits, signed));
                assert!(!fits_integer(low - 1, bits, signed));
                assert!(!fits_integer(high + 1, bits, signed));
            }
        }
    }
}
