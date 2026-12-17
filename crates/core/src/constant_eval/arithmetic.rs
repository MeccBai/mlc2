use crate::ast::{
    operand::ConstValue,
    symbols::Resolution,
    types::{CompileType, base_type::DataType},
};
use crate::infer::numeric::integer_fits;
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
    let CompileType::Base(ty) = symbols.get_type(a.ty).unqualified(symbols) else {
        return None;
    };
    if op.is_comparison() {
        let CompileType::Base(right) = symbols.get_type(b.ty).unqualified(symbols) else {
            return None;
        };
        return Some(ConstValue {
            value: a.compare_numeric(op, b, ty, right)?.to_string(),
            ty: symbols.get_base(DataType::Boolean, 1, false),
        });
    }
    if symbols.get_type(a.ty).unqualified(symbols) != symbols.get_type(b.ty).unqualified(symbols) {
        return None;
    }
    let value = match ty.data_type() {
        DataType::Integer => {
            let a: i128 = a.value.parse().ok()?;
            let b: i128 = b.value.parse().ok()?;
            let result = match op {
                Add | Subtract | Multiply | Divide | Remainder => {
                    match checked_integer(op, a, b, ty) {
                        Ok(value) => value,
                        Err(reason) => {
                            report(reason);
                            return None;
                        }
                    }
                }
                BitAnd => a & b,
                BitOr => a | b,
                BitXor => a ^ b,
                ShiftLeft if b >= 0 && b < ty.bits() as i128 => {
                    (a << b) & ((1i128 << ty.bits()) - 1)
                }
                ShiftRight if b >= 0 && b < ty.bits() as i128 => a >> b,
                _ => return None,
            };
            if ![a, b, result]
                .into_iter()
                .all(|value| integer_fits(value, ty))
            {
                report("integer overflow");
                return None;
            }
            result.to_string()
        }
        DataType::Float => {
            if ty.bits() == 32 {
                let a: f32 = a.value.parse().ok()?;
                let b: f32 = b.value.parse().ok()?;
                float_operation(op, a, b).ok()?.to_string()
            } else {
                let a: f64 = a.value.parse().ok()?;
                let b: f64 = b.value.parse().ok()?;
                float_operation(op, a, b).ok()?.to_string()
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

impl ConstValue {
    pub fn compare_numeric(
        &self,
        op: &Operator,
        other: &Self,
        left: &crate::ast::types::BaseType,
        right: &crate::ast::types::BaseType,
    ) -> Option<bool> {
        fn compare<T: PartialOrd>(op: &Operator, a: T, b: T) -> Option<bool> {
            use Operator::*;
            Some(match op {
                Equal => a == b,
                NotEqual => a != b,
                Less => a < b,
                LessOrEqual => a <= b,
                Greater => a > b,
                GreaterOrEqual => a >= b,
                _ => return None,
            })
        }
        fn widen(text: &str, ty: &crate::ast::types::BaseType) -> Option<f64> {
            match ty.data_type() {
                DataType::Integer => Some(text.parse::<i128>().ok()? as f64),
                DataType::Float if ty.bits() == 32 => text.parse::<f32>().ok().map(f64::from),
                DataType::Float => text.parse().ok(),
                DataType::Boolean => None,
            }
        }
        if left.data_type() == DataType::Integer && right.data_type() == DataType::Integer {
            return compare(
                op,
                self.value.parse::<i128>().ok()?,
                other.value.parse::<i128>().ok()?,
            );
        }
        compare(op, widen(&self.value, left)?, widen(&other.value, right)?)
    }
}

/// Operations whose overflow or invalid divisor must be reported before narrowing.
/// Bit operations retain their caller's representation and shift policy.
pub fn checked_integer(
    op: &Operator,
    a: i128,
    b: i128,
    ty: &crate::ast::types::BaseType,
) -> Result<i128, &'static str> {
    use Operator::*;
    if matches!(op, Divide | Remainder) {
        if b == 0 {
            return Err("division by zero");
        }
        if ty.signed() && b == -1 && a == -(1i128 << (ty.bits() - 1)) {
            return Err(if matches!(op, Divide) {
                "signed division overflow (MIN / -1)"
            } else {
                "signed remainder overflow (MIN % -1)"
            });
        }
    }
    let result = match op {
        Add => a.checked_add(b),
        Subtract => a.checked_sub(b),
        Multiply => a.checked_mul(b),
        Divide => a.checked_div(b),
        Remainder => a.checked_rem(b),
        _ => unreachable!("checked integer arithmetic operator"),
    }
    .ok_or("integer overflow")?;
    if !integer_fits(result, ty) {
        return Err("integer overflow");
    }
    Ok(result)
}
pub fn float_operation<T>(op: &Operator, left: T, right: T) -> Result<T, &'static str>
where
    T: std::ops::Add<Output = T>
        + std::ops::Sub<Output = T>
        + std::ops::Mul<Output = T>
        + std::ops::Div<Output = T>
        + std::ops::Rem<Output = T>,
{
    use Operator::*;
    Ok(match op {
        Add => left + right,
        Subtract => left - right,
        Multiply => left * right,
        Divide => left / right,
        Remainder => left % right,
        _ => return Err("floating-point operator"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::types::BaseType;

    #[test]
    fn checked_integer_uses_the_operands_width_and_signedness() {
        use Operator::*;
        for bits in [8, 16, 32, 64] {
            let CompileType::Base(signed) = BaseType::new(DataType::Integer, true, bits) else {
                unreachable!()
            };
            let CompileType::Base(unsigned) = BaseType::new(DataType::Integer, false, bits) else {
                unreachable!()
            };
            let min = -(1i128 << (bits - 1));
            assert_eq!(
                checked_integer(&Divide, min, -1, &signed),
                Err("signed division overflow (MIN / -1)")
            );
            assert_eq!(
                checked_integer(&Remainder, min, -1, &signed),
                Err("signed remainder overflow (MIN % -1)")
            );
            for op in [Divide, Remainder] {
                assert_eq!(
                    checked_integer(&op, 1, 0, &unsigned),
                    Err("division by zero")
                );
            }
            assert_eq!(
                checked_integer(&Add, -min - 1, 1, &signed),
                Err("integer overflow")
            );
            assert_eq!(checked_integer(&Add, -min - 1, 1, &unsigned), Ok(-min));
            assert_eq!(
                checked_integer(&Subtract, 0, 1, &unsigned),
                Err("integer overflow")
            );
        }
    }

    #[test]
    fn float_operations_preserve_ieee_zero_divisors() {
        assert_eq!(
            float_operation(&Operator::Divide, 1f32, -0.0),
            Ok(f32::NEG_INFINITY)
        );
        assert!(
            float_operation(&Operator::Remainder, 1f64, 0.0)
                .unwrap()
                .is_nan()
        );
    }
}
