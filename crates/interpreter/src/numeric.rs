use crate::{EvalError, Interpreter, Value};
use mlc_core::ast::{
    TypeIndex,
    operand::ConstValue,
    types::{BaseType, CompileType, base_type::DataType},
};
use mlc_syntax::operators::Operator;

impl Interpreter<'_> {
    pub(crate) fn validate_scalar(&self, literal: &ConstValue) -> Result<(), EvalError> {
        let base = self.scalar_type(literal.ty)?;
        let valid = match base.data_type() {
            DataType::Integer => {
                let value = parse_integer(literal)?;
                wrap(value, base) == value
            }
            DataType::Boolean => matches!(literal.value.as_str(), "false" | "true"),
            DataType::Float => parse_float(literal, base).is_ok(),
        };
        if valid {
            Ok(())
        } else {
            Err(EvalError::Invalid(
                "constant argument is outside its type range",
            ))
        }
    }

    pub(crate) fn scalar_type(&self, ty: TypeIndex) -> Result<&BaseType, EvalError> {
        match self.symbols.get_type(ty).unqualified() {
            CompileType::Base(base) => Ok(base),
            CompileType::Enum(kind) => self.scalar_type(kind.underlying),
            _ => Err(EvalError::Unsupported("non-scalar numeric operation")),
        }
    }

    pub(crate) fn cast(&self, value: Value, target: TypeIndex) -> Result<Value, EvalError> {
        if target.has_res(self.symbols) {
            return Err(EvalError::Unsupported(
                "owned type requires destructor execution",
            ));
        }
        let input = match value {
            Value::Scalar(input) => input,
            Value::Wide(value) => return self.integer_cast(value, target),
            value => return Ok(value),
        };
        if input.ty.is_empty() || input.ty == target {
            return Ok(Value::Scalar(input));
        }
        if self.symbols.get_type(input.ty).unqualified()
            == self.symbols.get_type(target).unqualified()
        {
            return Ok(Value::scalar(target, input.value));
        }
        let source = self.scalar_type(input.ty)?;
        let output = self.scalar_type(target)?;
        match (source.data_type(), output.data_type()) {
            (DataType::Float, DataType::Float) => {
                float_value(target, output, parse_float(&input, source)?)
            }
            (DataType::Float, _) => {
                let value = parse_float(&input, source)?.trunc();
                let limit = (1_u128 << (output.bits() - usize::from(output.signed()))) as f64;
                let min = if output.signed() { -limit } else { 0.0 };
                if !value.is_finite() || value < min || value >= limit {
                    return Err(EvalError::Undefined(
                        "float is outside the integer cast range",
                    ));
                }
                self.integer_cast(value as i128, target)
            }
            (_, DataType::Float) => {
                let value = parse_integer(&input)?;
                if output.bits() == 32 {
                    let result = value as f32;
                    return Ok(Value::scalar(target, result.to_string()));
                }
                float_value(target, output, value as f64)
            }
            _ => self.integer_cast(parse_integer(&input)?, target),
        }
    }

    fn integer_cast(&self, value: i128, target: TypeIndex) -> Result<Value, EvalError> {
        let output = self.scalar_type(target)?;
        if output.data_type() == DataType::Boolean {
            return Ok(Value::scalar(target, ((value & 1) != 0).to_string()));
        }
        Ok(Value::scalar(target, wrap(value, output).to_string()))
    }

    pub(crate) fn unary(
        &self,
        op: &Operator,
        input: Value,
        ty: TypeIndex,
    ) -> Result<Value, EvalError> {
        use Operator::*;
        let input = input.scalar_value()?;
        let source = self.scalar_type(input.ty)?;
        match (op, source.data_type()) {
            (Negate, DataType::Float) => float_value(ty, source, -parse_float(&input, source)?),
            (Negate, _) => self.integer_cast(-parse_integer(&input)?, ty),
            (BitNot, _) => self.integer_cast(!parse_integer(&input)?, ty),
            (LogicalNot, _) => Ok(Value::scalar(ty, (!truth(&input)?).to_string())),
            (BitPattern, DataType::Float) => {
                let value = parse_float(&input, source)?;
                let bits = if source.bits() == 32 {
                    (value as f32).to_bits() as i128
                } else {
                    value.to_bits() as i128
                };
                self.integer_cast(bits, ty)
            }
            (BitPattern, _) => self.integer_cast(parse_integer(&input)?, ty),
            _ => Err(EvalError::Unsupported("unary operator")),
        }
    }

    pub(crate) fn binary(
        &self,
        op: &Operator,
        left: Value,
        right: Value,
    ) -> Result<Value, EvalError> {
        use Operator::*;
        if let (Value::String(left), Value::String(right)) = (&left, &right) {
            return compare(op, left, right)
                .map(|value| self.boolean(value))
                .ok_or(EvalError::Unsupported("operator on str"));
        }
        let left = left.scalar_value()?;
        let right = right.scalar_value()?;
        let base = self.scalar_type(left.ty)?;
        if op.is_comparison() && base.data_type() != DataType::Boolean {
            let result = left
                .compare_numeric(op, &right, base, self.scalar_type(right.ty)?)
                .ok_or(EvalError::Invalid("invalid numeric comparison"))?;
            return Ok(self.boolean(result));
        }
        if base.data_type() == DataType::Float {
            let a = parse_float(&left, base)?;
            let b = parse_float(&right, base)?;
            if let Some(result) = compare(op, &a, &b) {
                return Ok(self.boolean(result));
            }
            return if base.bits() == 32 {
                float_value(
                    left.ty,
                    base,
                    float_operation(op, a as f32, b as f32)? as f64,
                )
            } else {
                float_value(left.ty, base, float_operation(op, a, b)?)
            };
        }
        let a = parse_integer(&left)?;
        let b = parse_integer(&right)?;
        if let Some(result) = compare(op, &a, &b) {
            return Ok(self.boolean(result));
        }
        let result = match op {
            Add | Subtract | Multiply => {
                let value = match op {
                    Add => a.checked_add(b),
                    Subtract => a.checked_sub(b),
                    _ => a.checked_mul(b),
                };
                value.filter(|v| wrap(*v, base) == *v)
                    .ok_or(EvalError::Undefined("integer overflow"))?
            }
            Divide | Remainder if b == 0 => return Err(EvalError::Undefined("division by zero")),
            Divide | Remainder if base.signed() && a == -(1_i128 << (base.bits() - 1)) && b == -1 => {
                return Err(EvalError::Undefined(if matches!(op, Divide) {
                    "signed division overflow (MIN / -1)"
                } else {
                    "signed remainder overflow (MIN % -1)"
                }));
            }
            Divide => a / b,
            Remainder => a % b,
            BitAnd => a & b,
            BitOr => a | b,
            BitXor => a ^ b,
            ShiftLeft | ShiftRight if !(0..base.bits() as i128).contains(&b) => {
                return Err(EvalError::Undefined("shift count is out of range"));
            }
            ShiftLeft => a << b,
            ShiftRight => a >> b,
            _ => return Err(EvalError::Unsupported("binary operator")),
        };
        self.integer_cast(result, left.ty)
    }

    pub(crate) fn boolean(&self, value: bool) -> Value {
        Value::scalar(self.base(DataType::Boolean, 8, false), value.to_string())
    }

    pub(crate) fn is_zero(&self, value: Value) -> Result<bool, EvalError> {
        let scalar = value.scalar_value()?;
        let base = self.scalar_type(scalar.ty)?;
        if base.data_type() == DataType::Float {
            Ok(false)
        } else {
            Ok(parse_integer(&scalar)? == 0)
        }
    }
}

pub(crate) fn truth(value: &ConstValue) -> Result<bool, EvalError> {
    Ok(parse_integer(value)? != 0)
}

pub(crate) fn parse_integer(value: &ConstValue) -> Result<i128, EvalError> {
    match value.value.as_str() {
        "true" => Ok(1),
        "false" => Ok(0),
        text => text
            .parse()
            .map_err(|_| EvalError::Invalid("expected integer")),
    }
}

fn parse_float(value: &ConstValue, base: &BaseType) -> Result<f64, EvalError> {
    let parsed = if base.bits() == 32 {
        value.value.parse::<f32>().map(f64::from)
    } else {
        value.value.parse()
    };
    parsed.map_err(|_| EvalError::Invalid("expected float"))
}

fn wrap(value: i128, base: &BaseType) -> i128 {
    let width = base.bits();
    let range = 1_i128 << width;
    let value = value & (range - 1);
    if base.signed() && value >= range / 2 {
        value - range
    } else {
        value
    }
}

fn float_value(ty: TypeIndex, base: &BaseType, value: f64) -> Result<Value, EvalError> {
    let value = if base.bits() == 32 {
        f64::from(value as f32)
    } else {
        value
    };
    Ok(Value::scalar(ty, value.to_string()))
}

fn compare<T: PartialOrd>(op: &Operator, left: &T, right: &T) -> Option<bool> {
    use Operator::*;
    Some(match op {
        Equal => left == right,
        NotEqual => left != right,
        Less => left < right,
        LessOrEqual => left <= right,
        Greater => left > right,
        GreaterOrEqual => left >= right,
        _ => return None,
    })
}

fn float_operation<T>(op: &Operator, left: T, right: T) -> Result<T, EvalError>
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
        _ => return Err(EvalError::Unsupported("floating-point operator")),
    })
}
