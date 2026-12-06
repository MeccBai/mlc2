use crate::ast::{
    Config, TypeIndex,
    expression::{ConstValue, Expression, InfixStep, infix_steps, operators::Operator},
    linear::ConstantData,
    symbols::Resolution,
    types::{CompileType, base_type::DataType},
};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::Span;

/// The materialization boundary for consumers requiring a constant value.
/// Typed recipes can be replaced by a richer evaluator without changing callers.
#[derive(Clone)]
pub(crate) enum ConstantValue {
    Immediate(ConstantData),
    Checked(Box<Expression>),
    Negated(Box<Self>),
    Infix(Vec<Self>, Vec<Operator>),
    Aggregate(TypeIndex, bool, Vec<Self>),
    Field(Box<Self>, usize),
    Index(Box<Self>, Box<Self>),
}

impl ConstantValue {
    pub(crate) fn is_inline(&self) -> bool {
        match self {
            Self::Checked(_) => false,
            Self::Immediate(_) => true,
            Self::Negated(value) | Self::Field(value, _) => value.is_inline(),
            Self::Index(base, index) => base.is_inline() && index.is_inline(),
            Self::Infix(values, _) | Self::Aggregate(_, _, values) => {
                values.iter().all(Self::is_inline)
            }
        }
    }

    pub(crate) fn materialize(
        self,
        config: &mut Config,
        symbols: &dyn Resolution,
    ) -> Option<ConstantData> {
        match self {
            Self::Immediate(value) => Some(value),
            Self::Checked(expression) => expression.const_fold(config, symbols).constant_data(),
            Self::Negated(value) => {
                let mut scalar = value.scalar(config, symbols)?;
                if scalar.ty.is_empty() || !scalar.ty.is_integer(symbols) {
                    return None;
                }
                scalar.value = scalar
                    .value
                    .parse::<i128>()
                    .ok()?
                    .checked_neg()?
                    .to_string();
                Some(ConstantData::Scalar(scalar))
            }
            Self::Infix(operands, operators) => {
                let mut operands = operands.into_iter();
                let mut values = Vec::new();
                for step in infix_steps(&operators) {
                    match step {
                        InfixStep::Operand(_) => {
                            values.push(operands.next()?.scalar(config, symbols)?)
                        }
                        InfixStep::BeforeRight(_) => {}
                        InfixStep::Apply(op) => {
                            let right = values.pop()?;
                            let left = values.pop()?;
                            values.push(super::constants::arithmetic(&left, op, &right, symbols)?);
                        }
                    }
                }
                Some(ConstantData::Scalar(values.pop()?))
            }
            Self::Aggregate(ty, structure, children) => {
                let values = children
                    .into_iter()
                    .map(|child| child.materialize(config, symbols))
                    .collect::<Option<Vec<_>>>()?;
                Some(if structure {
                    ConstantData::Unit { ty, values }
                } else {
                    ConstantData::Array { ty, values }
                })
            }
            Self::Field(base, field) => {
                let ConstantData::Unit { values, .. } = base.materialize(config, symbols)? else {
                    return None;
                };
                values.into_iter().nth(field)
            }
            Self::Index(base, index) => {
                let index = index.scalar(config, symbols)?.value.parse::<usize>().ok()?;
                let ConstantData::Array { values, .. } = base.materialize(config, symbols)? else {
                    return None;
                };
                values.into_iter().nth(index)
            }
        }
    }

    pub(crate) fn scalar(
        self,
        config: &mut Config,
        symbols: &dyn Resolution,
    ) -> Option<ConstValue> {
        match self.materialize(config, symbols)? {
            ConstantData::Scalar(value) => Some(value),
            _ => None,
        }
    }
}

pub(crate) fn immediate(expression: &Expression) -> Option<ConstantData> {
    expression.constant_data()
}

pub(crate) fn check_integer_range(
    value: i128,
    target: TypeIndex,
    config: &mut Config,
    symbols: &dyn Resolution,
    span: Span,
) -> bool {
    let CompileType::Base(ty) = symbols.get_type(target).unqualified() else {
        unreachable!("integer target has a base type");
    };
    debug_assert_eq!(ty.data_type(), DataType::Integer);
    let bits = ty.bits();
    let (min, max) = if ty.signed() {
        (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1)
    } else {
        (0, (1i128 << bits) - 1)
    };
    if (min..=max).contains(&value) {
        return true;
    }
    config.submit_error(
        CompileError::IllegalUse(IllegalUseError::IntegerConstantOutOfRange {
            value: value.to_string(),
            target: ty.format(),
        }),
        span,
    );
    false
}
