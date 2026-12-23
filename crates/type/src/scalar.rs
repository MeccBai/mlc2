//! Width-sensitive primitives shared by static recipes and the ELIR interpreter.
use crate::{BaseType, DataType};

pub enum Number {
    Integer(i128),
    Float(f64),
}

impl Number {
    pub fn parse(text: &str, source: &BaseType) -> Option<Self> {
        match source.data_type() {
            DataType::Integer => text.parse().ok().map(Self::Integer),
            DataType::Boolean => match text {
                "true" | "1" => Some(Self::Integer(1)),
                "false" | "0" => Some(Self::Integer(0)),
                _ => None,
            },
            DataType::Float if source.bits() == 32 => {
                text.parse::<f32>().ok().map(|v| Self::Float(v.into()))
            }
            DataType::Float => text.parse().ok().map(Self::Float),
        }
    }

    /// Explicit conversions, after the caller has checked that the cast is allowed.
    /// Undefined float-to-integer results must not be folded to a saturated value.
    pub fn cast(self, target: &BaseType) -> Option<String> {
        if target.data_type() == DataType::Float {
            return Some(match self {
                Self::Integer(v) if target.bits() == 32 => (v as f32).to_string(),
                Self::Integer(v) => (v as f64).to_string(),
                Self::Float(v) => float_text(v, target),
            });
        }
        let value = match self {
            Self::Integer(v) => v,
            Self::Float(v) => {
                let n = v.trunc();
                // A boolean occupies a byte in storage but conversions target i1.
                let bits = if target.data_type() == DataType::Boolean {
                    1
                } else {
                    target.bits()
                };
                let limit = (1_u128 << (bits - usize::from(target.signed()))) as f64;
                let min = if target.signed() { -limit } else { 0.0 };
                if !n.is_finite() || n < min || n >= limit {
                    return None;
                }
                n as i128
            }
        };
        Some(if target.data_type() == DataType::Boolean {
            ((value & 1) != 0).to_string()
        } else {
            wrap(value, target).to_string()
        })
    }
}

pub fn wrap(value: i128, base: &BaseType) -> i128 {
    let range = 1i128 << base.bits();
    let value = value & (range - 1);
    if base.signed() && value >= range / 2 {
        value - range
    } else {
        value
    }
}

pub fn float_text(value: f64, base: &BaseType) -> String {
    if base.bits() == 32 {
        f64::from(value as f32)
    } else {
        value
    }
    .to_string()
}

pub fn float_bits(text: &str, base: &BaseType) -> Option<i128> {
    if base.bits() == 32 {
        Some(text.parse::<f32>().ok()?.to_bits() as i128)
    } else {
        Some(text.parse::<f64>().ok()?.to_bits() as i128)
    }
}

pub fn first_byte(text: &str) -> u8 {
    text.as_bytes().first().copied().unwrap_or_default()
}

pub fn string_view(text: &str, start: usize, length: usize) -> Option<&str> {
    text.get(start..start.checked_add(length)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(kind: DataType, signed: bool, bits: usize) -> BaseType {
        BaseType::new(kind, signed, bits)
    }
    #[test]
    fn conversion_observes_target_width() {
        assert_eq!(wrap(255, &base(DataType::Integer, true, 8)), -1);
        assert_eq!(wrap(-1, &base(DataType::Integer, false, 8)), 255);
        let single = base(DataType::Float, true, 32);
        assert_eq!(float_bits("-0", &single), Some(1 << 31));
        assert_eq!(float_text(16777217.0, &single), "16777216");
        let i8 = base(DataType::Integer, true, 8);
        assert_eq!(Number::Float(-7.9).cast(&i8).as_deref(), Some("-7"));
        assert_eq!(Number::Float(128.0).cast(&i8), None);
        assert_eq!(Number::Float(f64::NAN).cast(&i8), None);
        let boolean = base(DataType::Boolean, false, 8);
        assert_eq!(Number::Float(2.0).cast(&boolean), None);
        assert_eq!(Number::Integer(2).cast(&boolean).as_deref(), Some("false"));
    }
    #[test]
    fn string_offsets_are_bytes() {
        assert_eq!(first_byte(""), 0);
        assert_eq!(first_byte("中"), 0xe4);
        assert_eq!(string_view("中", 0, 3), Some("中"));
        assert_eq!(string_view("中", 1, 2), None);
        assert_eq!(string_view("中", 1, usize::MAX), None);
    }
}
pub fn representable(value: &Number, target: &BaseType) -> bool {
    match (value, target.data_type()) {
        (Number::Integer(value), DataType::Integer) => integer_fits(*value, target),
        (Number::Float(value), DataType::Integer) => {
            value.is_finite() && value.fract() == 0.0 && integer_fits(*value as i128, target)
        }
        (Number::Integer(value), DataType::Float) => {
            let magnitude = value.unsigned_abs();
            let significant = if magnitude == 0 {
                0
            } else {
                128 - magnitude.leading_zeros() - magnitude.trailing_zeros()
            };
            significant <= if target.bits() == 32 { 24 } else { 53 }
        }
        (Number::Float(value), DataType::Float) => {
            value.is_nan() || target.bits() == 64 || *value == *value as f32 as f64
        }
        _ => false,
    }
}

pub fn integer_fits(value: i128, target: &BaseType) -> bool {
    let (min, max) = if target.signed() {
        (
            -(1i128 << (target.bits() - 1)),
            (1i128 << (target.bits() - 1)) - 1,
        )
    } else {
        (0, (1i128 << target.bits()) - 1)
    };
    (min..=max).contains(&value)
}
