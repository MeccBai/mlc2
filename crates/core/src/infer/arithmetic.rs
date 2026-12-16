use crate::ast::{
    operand::ConstValue,
    symbols::Resolution,
    types::{CompileType, base_type::DataType},
};
use mlc_syntax::operators::Operator;

pub(super) fn arithmetic(
    a: &ConstValue,
    op: &Operator,
    b: &ConstValue,
    symbols: &dyn Resolution,
    mut report: impl FnMut(&'static str),
) -> Option<ConstValue> {
    use Operator::*;
    if a.ty.is_empty() || b.ty.is_empty() {
        return None;
    }
    let CompileType::Base(ty) = symbols.get_type(a.ty).unqualified() else {
        return None;
    };
    if op.is_comparison() {
        let CompileType::Base(right) = symbols.get_type(b.ty).unqualified() else {
            return None;
        };
        return Some(ConstValue {
            value: a.compare_numeric(op, b, ty, right)?.to_string(),
            ty: symbols.get_base(DataType::Boolean, 1, false),
        });
    }
    if symbols.get_type(a.ty).unqualified() != symbols.get_type(b.ty).unqualified() {
        return None;
    }
    let value = match ty.data_type() {
        DataType::Integer => {
            let a: i128 = a.value.parse().ok()?;
            let b: i128 = b.value.parse().ok()?;
            if b == 0 && matches!(op, Divide | Remainder) {
                report("division by zero");
                return None;
            }
            if ty.signed() && b == -1 && a == -(1i128 << (ty.bits() - 1))
                && matches!(op, Divide | Remainder)
            {
                report(if matches!(op, Divide) {
                    "signed division overflow (MIN / -1)"
                } else {
                    "signed remainder overflow (MIN % -1)"
                });
                return None;
            }
            let result = match op {
                Add => a.checked_add(b),
                Subtract => a.checked_sub(b),
                Multiply => a.checked_mul(b),
                Divide => a.checked_div(b),
                Remainder => a.checked_rem(b),
                BitAnd => Some(a & b),
                BitOr => Some(a | b),
                BitXor => Some(a ^ b),
                ShiftLeft if b >= 0 && b < ty.bits() as i128 => {
                    Some((a << b) & ((1i128 << ty.bits()) - 1))
                }
                ShiftRight if b >= 0 && b < ty.bits() as i128 => Some(a >> b),
                _ => return None,
            }
            .or_else(|| {
                report("integer overflow");
                None
            })?;
            let bits = ty.bits();
            let (min, max) = if ty.signed() {
                let bound = 1i128.checked_shl(bits.checked_sub(1)? as u32)?;
                (-bound, bound - 1)
            } else {
                (0, 1i128.checked_shl(bits as u32)? - 1)
            };
            if ![a, b, result].iter().all(|v| (min..=max).contains(v)) {
                report("integer overflow");
                return None;
            }
            result.to_string()
        }
        DataType::Float => {
            if ty.bits() == 32 {
                let a: f32 = a.value.parse().ok()?;
                let b: f32 = b.value.parse().ok()?;
                let result = match op {
                    Add => a + b,
                    Subtract => a - b,
                    Multiply => a * b,
                    Divide => a / b,
                    Remainder => a % b,
                    _ => return None,
                };
                result.to_string()
            } else {
                let a: f64 = a.value.parse().ok()?;
                let b: f64 = b.value.parse().ok()?;
                let result = match op {
                    Add => a + b,
                    Subtract => a - b,
                    Multiply => a * b,
                    Divide => a / b,
                    Remainder => a % b,
                    _ => return None,
                };
                result.to_string()
            }
        }
        DataType::Boolean => {
            let a = match a.value.as_str() {
                "true" => true,
                "false" => false,
                _ => return None,
            };
            let b = match b.value.as_str() {
                "true" => true,
                "false" => false,
                _ => return None,
            };
            match op {
                BitAnd => a & b,
                BitOr => a | b,
                BitXor => a ^ b,
                ShiftLeft | ShiftRight if !b => a,
                _ => return None,
            }
            .to_string()
        }
    };
    Some(ConstValue { value, ty: a.ty })
}
