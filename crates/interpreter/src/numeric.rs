use crate::{EvalError, Interpreter, Value};
use mlc_eval::scalar::{Number, float_bits, float_text, wrap};
use mlc_semantic::ast::ops::*;
use mlc_semantic::ast::{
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
        match self.symbols.get_type(ty).unqualified(self.symbols) {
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
        if self.symbols.get_type(input.ty).unqualified(self.symbols)
            == self.symbols.get_type(target).unqualified(self.symbols)
        {
            return Ok(Value::scalar(target, input.value));
        }
        let source = self.scalar_type(input.ty)?;
        let output = self.scalar_type(target)?;
        let value = Number::parse(&input.value, source)
            .ok_or(EvalError::Invalid("expected scalar"))?
            .cast(output)
            .ok_or(EvalError::Undefined(
                "float is outside the integer cast range",
            ))?;
        Ok(Value::scalar(target, value))
    }

    fn integer_cast(&self, value: i128, target: TypeIndex) -> Result<Value, EvalError> {
        let output = self.scalar_type(target)?;
        Ok(Value::scalar(
            target,
            Number::Integer(value).cast(output).unwrap(),
        ))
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
                let bits =
                    float_bits(&input.value, source).ok_or(EvalError::Invalid("expected float"))?;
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
            let result = mlc_eval::compare_numeric(
                &left.value,
                op,
                &right.value,
                base,
                self.scalar_type(right.ty)?,
            )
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
                    mlc_eval::float_operation(op, a as f32, b as f32)
                        .map_err(EvalError::Unsupported)? as f64,
                )
            } else {
                float_value(
                    left.ty,
                    base,
                    mlc_eval::float_operation(op, a, b).map_err(EvalError::Unsupported)?,
                )
            };
        }
        let a = parse_integer(&left)?;
        let b = parse_integer(&right)?;
        if let Some(result) = compare(op, &a, &b) {
            return Ok(self.boolean(result));
        }
        let result = match op {
            Add | Subtract | Multiply | Divide | Remainder => {
                mlc_eval::checked_integer(op, a, b, base).map_err(EvalError::Undefined)?
            }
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

fn float_value(ty: TypeIndex, base: &BaseType, value: f64) -> Result<Value, EvalError> {
    Ok(Value::scalar(ty, float_text(value, base)))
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
