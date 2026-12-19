use super::scalar;
use crate::ast::{
    Config, TypeIndex,
    linear::{ConstantData, EirError},
    operand::{ConstValue, InfixStep, infix_steps},
    symbols::Resolution,
    types::{CompileType, base_type::DataType},
};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::Span;
use mlc_syntax::operators::Operator;

/// The materialization boundary for consumers requiring a constant value.
/// Typed recipes can be replaced by a richer evaluator without changing callers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ConstantValue {
    Immediate(ConstantData),
    If(Box<Self>, Box<[Option<Self>; 2]>),
    Match(Box<Self>, Vec<(Option<ConstantData>, Option<Self>)>),
    // A local const initialized by the CTFE worker has no host value yet.
    Deferred,
    BuiltinUnary {
        kind: crate::ast::builtins::Builtin,
        value: Box<Self>,
        ty: TypeIndex,
    },
    StringOperation {
        kind: crate::ast::builtins::Builtin,
        values: Vec<Self>,
        ty: TypeIndex,
        span: Span,
    },
    BitPattern(Box<Self>, TypeIndex),
    BitNot(Box<Self>),
    Call {
        function: crate::ast::FuncIndex,
        arguments: Vec<(Span, Self)>,
        span: Span,
    },
    ConvertScalar(Box<Self>, TypeIndex),
    Negated(Box<Self>),
    Infix(Vec<Self>, Vec<Operator>),
    Aggregate(TypeIndex, bool, Vec<Self>),
    Field(Box<Self>, usize),
    Index(Box<Self>, Box<Self>, Span),
}

impl ConstantValue {
    pub(crate) fn is_inline(&self) -> bool {
        match self {
            Self::If(test, branches) => {
                test.is_inline() && branches.iter().flatten().all(Self::is_inline)
            }
            Self::Match(test, arms) => {
                test.is_inline()
                    && arms
                        .iter()
                        .all(|(_, a)| a.as_ref().is_none_or(Self::is_inline))
            }
            Self::Deferred | Self::Call { .. } => false,
            Self::Immediate(_) => true,
            Self::BuiltinUnary { value, .. }
            | Self::BitPattern(value, _)
            | Self::BitNot(value)
            | Self::ConvertScalar(value, _)
            | Self::Negated(value)
            | Self::Field(value, _) => value.is_inline(),
            Self::Index(base, index, _) => base.is_inline() && index.is_inline(),
            Self::Infix(values, _)
            | Self::Aggregate(_, _, values)
            | Self::StringOperation { values, .. } => values.iter().all(Self::is_inline),
        }
    }

    pub(crate) fn materialize(
        self,
        config: &mut Config,
        symbols: &dyn Resolution,
    ) -> Option<ConstantData> {
        self.evaluate(config, symbols, None)
    }

    pub(crate) fn evaluate(
        self,
        config: &mut Config,
        symbols: &dyn Resolution,
        required: Option<Span>,
    ) -> Option<ConstantData> {
        match self {
            Self::Immediate(value) => Some(value),
            Self::If(test, branches) => {
                let ConstantData::Scalar(value) = test.evaluate(config, symbols, required)? else {
                    return None;
                };
                let [yes, no] = *branches;
                let selected = if matches!(value.value.as_str(), "true" | "1") {
                    yes
                } else {
                    no
                };
                selected?.evaluate(config, symbols, required)
            }
            Self::Match(test, arms) => {
                let key = test.evaluate(config, symbols, required)?;
                let mut fallback = None;
                for (pattern, body) in arms {
                    match pattern {
                        Some(p) if p.matches_pattern(&key) => {
                            return body?.evaluate(config, symbols, required);
                        }
                        None => fallback = body,
                        _ => {}
                    }
                }
                fallback?.evaluate(config, symbols, required)
            }
            Self::Deferred => None,
            Self::BuiltinUnary { kind, value, ty } => {
                use crate::ast::builtins::Builtin;
                let value = match (kind, value.evaluate(config, symbols, required)?) {
                    (Builtin::ConstCStr | Builtin::StrAsPtr, ConstantData::String(text)) => {
                        return Some(ConstantData::StringPointer(text));
                    }
                    (Builtin::StrLen, ConstantData::String(text)) => text.len().to_string(),
                    (Builtin::StrFirstByte, ConstantData::String(text)) => {
                        scalar::first_byte(&text).to_string()
                    }
                    (Builtin::Cast, ConstantData::Scalar(value)) => {
                        cast_scalar(value, ty, symbols)?
                    }
                    _ => return None,
                };
                Some(ConstantData::Scalar(ConstValue { ty, value }))
            }
            Self::StringOperation {
                kind,
                values,
                ty,
                span,
            } => {
                use crate::ast::builtins::Builtin;
                let values = values
                    .into_iter()
                    .map(|value| value.evaluate(config, symbols, required))
                    .collect::<Option<Vec<_>>>()?;
                let index = |value: &ConstValue| value.value.parse::<usize>().ok();
                match (kind, values.as_slice()) {
                    (Builtin::StrEq, [ConstantData::String(left), ConstantData::String(right)]) => {
                        Some(ConstantData::Scalar(ConstValue {
                            ty,
                            value: (left == right).to_string(),
                        }))
                    }
                    (Builtin::StrAt, [ConstantData::String(text), ConstantData::Scalar(at)]) => {
                        index(at)
                            .and_then(|at| text.as_bytes().get(at))
                            .map(|byte| {
                                ConstantData::Scalar(ConstValue {
                                    ty,
                                    value: byte.to_string(),
                                })
                            })
                    }
                    (
                        Builtin::StrView,
                        [
                            ConstantData::String(text),
                            ConstantData::Scalar(start),
                            ConstantData::Scalar(length),
                        ],
                    ) => index(start)
                        .zip(index(length))
                        .and_then(|(start, length)| scalar::string_view(text, start, length))
                        .map(|view| ConstantData::String(view.into())),
                    _ => None,
                }
                .or_else(|| {
                    config.submit_error(
                        CompileError::IllegalUse(IllegalUseError::InvalidBuiltinArgument {
                            name: match kind {
                                Builtin::StrAt => "str::at",
                                Builtin::StrView => "str::view",
                                _ => "str::eq",
                            }
                            .into(),
                        }),
                        span,
                    );
                    None
                })
            }
            Self::BitPattern(value, ty) => {
                let input = value.evaluate_scalar(config, symbols, required)?;
                let CompileType::Base(base) = symbols.get_type(input.ty).unqualified(symbols)
                else {
                    return None;
                };
                let bits = base.bits();
                let value = match base.data_type() {
                    DataType::Boolean => input.value,
                    DataType::Integer => ((input.value.parse::<i128>().ok()? as u128)
                        & ((1u128 << bits) - 1))
                        .to_string(),
                    DataType::Float => scalar::float_bits(&input.value, base)?.to_string(),
                };
                Some(ConstantData::Scalar(ConstValue { ty, value }))
            }
            Self::BitNot(value) => {
                let ConstValue { ty, value } = value.evaluate_scalar(config, symbols, required)?;
                let CompileType::Base(base) = symbols.get_type(ty).unqualified(symbols) else {
                    return None;
                };
                let value = match base.data_type() {
                    DataType::Boolean => match value.as_str() {
                        "true" => "false".into(),
                        "false" => "true".into(),
                        _ => return None,
                    },
                    DataType::Integer => {
                        (!value.parse::<i128>().ok()? & ((1i128 << base.bits()) - 1)).to_string()
                    }
                    _ => return None,
                };
                Some(ConstantData::Scalar(ConstValue { ty, value }))
            }
            Self::Call {
                function,
                arguments,
                span,
            } => {
                let executor = crate::constant_eval::executor()?;
                let symbol = symbols.get_function_regular(function);
                let result_type = symbol.ret_type?;
                if symbol
                    .attributes
                    .iter()
                    .any(crate::ast::attribute::FuncAttribute::uses_c_abi)
                {
                    config.submit_error(
                        CompileError::IllegalUse(IllegalUseError::ConstantEvaluation {
                            reason: "const functions cannot call C functions".into(),
                        }),
                        span,
                    );
                    return None;
                }
                let mut values = Vec::with_capacity(arguments.len());
                for (at, argument) in arguments {
                    let Some(value) = argument.evaluate(config, symbols, Some(at)) else {
                        if !config.is_poisoned() {
                            config.submit_error(
                                CompileError::IllegalUse(IllegalUseError::ConstantEvaluation {
                                    reason:
                                        "const function arguments must evaluate to constant values"
                                            .into(),
                                }),
                                at,
                            );
                        }
                        return None;
                    };
                    values.push(value);
                }
                let request = crate::constant_eval::CtfeCall {
                    function,
                    name: &symbol.name,
                    result_type,
                    arguments: &values,
                    span,
                };
                match executor.ctfe_call(request, symbols, config) {
                    Ok(value) => value,
                    Err(reason) => {
                        config.submit_error(
                            CompileError::IllegalUse(IllegalUseError::ConstantEvaluation {
                                reason: if reason.is_empty() {
                                    reason
                                } else {
                                    format!("`{}` failed: {reason}", symbol.name)
                                },
                            }),
                            span,
                        );
                        None
                    }
                }
            }
            Self::ConvertScalar(value, target) => {
                let literal = value.evaluate_scalar(config, symbols, required)?;
                crate::infer::numeric::normalize_scalar(&literal, target, symbols)
                    .map(ConstantData::Scalar)
            }
            Self::Negated(value) => {
                let mut scalar = value.evaluate_scalar(config, symbols, required)?;
                if scalar.ty.is_empty() {
                    return None;
                }
                let CompileType::Base(base) = symbols.get_type(scalar.ty).unqualified(symbols)
                else {
                    return None;
                };
                scalar.value = match base.data_type() {
                    DataType::Integer => scalar
                        .value
                        .parse::<i128>()
                        .ok()?
                        .checked_neg()?
                        .to_string(),
                    DataType::Float if base.bits() == 32 => {
                        (-scalar.value.parse::<f32>().ok()?).to_string()
                    }
                    DataType::Float => (-scalar.value.parse::<f64>().ok()?).to_string(),
                    DataType::Boolean => return None,
                };
                Some(ConstantData::Scalar(scalar))
            }
            Self::Infix(operands, operators) => {
                let mut operands = operands.into_iter();
                let mut values = Vec::new();
                for step in infix_steps(&operators) {
                    match step {
                        InfixStep::Operand(_) => values.push(
                            operands
                                .next()?
                                .evaluate_scalar(config, symbols, required)?,
                        ),
                        InfixStep::BeforeRight(_) => {}
                        InfixStep::Apply(op) => {
                            let right = values.pop()?;
                            let left = values.pop()?;
                            values.push(super::arithmetic::arithmetic(
                                &left,
                                op,
                                &right,
                                symbols,
                                |reason| {
                                    if let Some(span) = required {
                                        config.submit_error(
                                            CompileError::IllegalUse(
                                                IllegalUseError::ConstantEvaluation {
                                                    reason: format!(
                                                        "[Safe] {reason} in constant expression"
                                                    ),
                                                },
                                            ),
                                            span,
                                        );
                                    }
                                },
                            )?);
                        }
                    }
                }
                Some(ConstantData::Scalar(values.pop()?))
            }
            Self::Aggregate(ty, structure, children) => {
                let values = children
                    .into_iter()
                    .map(|child| child.evaluate(config, symbols, required))
                    .collect::<Option<Vec<_>>>()?;
                Some(if structure {
                    ConstantData::Unit { ty, values }
                } else {
                    ConstantData::Array { ty, values }
                })
            }
            Self::Field(base, field) => {
                let ConstantData::Unit { values, .. } = base.evaluate(config, symbols, required)?
                else {
                    return None;
                };
                values.into_iter().nth(field)
            }
            Self::Index(base, index, span) => {
                let index = index
                    .evaluate_scalar(config, symbols, required)?
                    .value
                    .parse::<i128>()
                    .ok()?;
                let ConstantData::Array { ty, values } =
                    base.evaluate(config, symbols, required)?
                else {
                    return None;
                };
                let CompileType::List(array) = symbols.get_type(ty).unqualified(symbols) else {
                    return None;
                };
                if index < 0 || index >= array.length as i128 {
                    config.submit_error(
                        CompileError::IllegalUse(IllegalUseError::ArrayIndexOutOfBounds {
                            index,
                            length: array.length,
                        }),
                        span,
                    );
                    return None;
                }
                values.into_iter().nth(index as usize)
            }
        }
    }

    pub(crate) fn scalar(
        self,
        config: &mut Config,
        symbols: &dyn Resolution,
    ) -> Option<ConstValue> {
        self.evaluate_scalar(config, symbols, None)
    }

    fn evaluate_scalar(
        self,
        config: &mut Config,
        symbols: &dyn Resolution,
        required: Option<Span>,
    ) -> Option<ConstValue> {
        match self.evaluate(config, symbols, required)? {
            ConstantData::Scalar(value) => Some(value),
            _ => None,
        }
    }
}

fn cast_scalar(value: ConstValue, ty: TypeIndex, symbols: &dyn Resolution) -> Option<String> {
    let CompileType::Base(target) = symbols.get_type(ty).unqualified(symbols) else {
        return None;
    };
    if value.ty.is_empty() {
        return None;
    }
    let CompileType::Base(source) = symbols.get_type(value.ty).unqualified(symbols) else {
        return None;
    };
    scalar::Number::parse(&value.value, source)?.cast(target)
}

pub(crate) fn check_integer_range(
    value: i128,
    target: TypeIndex,
    config: &mut Config,
    symbols: &dyn Resolution,
    span: Span,
) -> bool {
    if let Err(error) = crate::infer::numeric::integer_range(value, target, symbols) {
        config.submit_error(CompileError::IllegalUse(error), span);
        return false;
    }
    true
}

pub(crate) fn check_arithmetic(
    config: &mut Config,
    operand: impl Fn(usize) -> (Option<ConstantValue>, Span),
    operators: &[Operator],
    symbols: &dyn Resolution,
) -> Result<(), EirError> {
    if !operators.iter().any(|op| {
        matches!(
            op,
            Operator::Add
                | Operator::Subtract
                | Operator::Multiply
                | Operator::Divide
                | Operator::Remainder
        )
    }) {
        return Ok(());
    }
    let mut stack: Vec<(Option<ConstantValue>, Span)> = Vec::new();
    for step in infix_steps(operators) {
        match step {
            InfixStep::Operand(index) => {
                stack.push(operand(index));
            }
            InfixStep::BeforeRight(_) => {}
            InfixStep::Apply(op) => {
                let (right, right_span) = stack.pop().unwrap();
                let (left, left_span) = stack.pop().unwrap();
                reject_zero_divisor(config, op, right.as_ref(), right_span, symbols)?;
                let result = left
                    .zip(right)
                    .map(|(left, right)| ConstantValue::Infix(vec![left, right], vec![op.clone()]));
                let span = Span::from(left_span.start..right_span.end);
                let result = match result {
                    Some(recipe) if recipe.is_inline() => {
                        let value = recipe.evaluate(config, symbols, Some(span));
                        if config.is_poisoned() {
                            return Err(EirError { span });
                        }
                        value.map(ConstantValue::Immediate)
                    }
                    other => other,
                };
                stack.push((result, span));
            }
        }
    }
    Ok(())
}

pub(crate) fn reject_zero_divisor(
    config: &mut Config,
    op: &Operator,
    recipe: Option<&ConstantValue>,
    span: Span,
    symbols: &dyn Resolution,
) -> Result<(), EirError> {
    if !matches!(op, Operator::Divide | Operator::Remainder) {
        return Ok(());
    }
    let Some(recipe) = recipe.filter(|recipe| recipe.is_inline()) else {
        return Ok(());
    };
    let literal = recipe.clone().scalar(config, symbols);
    if config.is_poisoned() {
        return Err(EirError { span });
    }
    if let Some(literal) = literal
        && let CompileType::Base(base) = symbols.get_type(literal.ty).unqualified(symbols)
    {
        if base.data_type() == DataType::Integer && literal.value.parse::<i128>() == Ok(0) {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::DivisionByZero),
                span,
            );
            return Err(EirError { span });
        }
    }
    Ok(())
}
