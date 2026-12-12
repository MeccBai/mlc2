use crate::ast::{
    Config, TypeIndex,
    linear::ConstantData,
    operand::{ConstValue, InfixStep, infix_steps},
    symbols::Resolution,
    types::{CompileType, base_type::DataType},
};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::Span;
use mlc_syntax::operators::Operator;

/// The materialization boundary for consumers requiring a constant value.
/// Typed recipes can be replaced by a richer evaluator without changing callers.
#[derive(Clone)]
pub(crate) enum ConstantValue {
    Immediate(ConstantData),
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
            Self::Deferred => None,
            Self::BuiltinUnary { kind, value, ty } => {
                use crate::ast::builtins::Builtin;
                let value = match (kind, value.evaluate(config, symbols, required)?) {
                    (Builtin::ConstCStr | Builtin::StrAsPtr, ConstantData::String(text)) => {
                        return Some(ConstantData::StringPointer(text));
                    }
                    (Builtin::StrLen, ConstantData::String(text)) => text.len().to_string(),
                    (Builtin::StrFirstByte, ConstantData::String(text)) => {
                        text.as_bytes().first().copied().unwrap_or(0).to_string()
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
                        .and_then(|(start, length)| text.get(start..start.checked_add(length)?))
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
                let CompileType::Base(base) = symbols.get_type(input.ty).unqualified() else {
                    return None;
                };
                let bits = base.bits();
                let value = match base.data_type() {
                    DataType::Boolean => input.value,
                    DataType::Integer => ((input.value.parse::<i128>().ok()? as u128)
                        & ((1u128 << bits) - 1))
                        .to_string(),
                    DataType::Float if bits == 32 => {
                        input.value.parse::<f32>().ok()?.to_bits().to_string()
                    }
                    DataType::Float => input.value.parse::<f64>().ok()?.to_bits().to_string(),
                };
                Some(ConstantData::Scalar(ConstValue { ty, value }))
            }
            Self::BitNot(value) => {
                let ConstValue { ty, value } = value.evaluate_scalar(config, symbols, required)?;
                let CompileType::Base(base) = symbols.get_type(ty).unqualified() else {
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
                if config.ctfe_worker {
                    return None;
                }
                let executor = crate::constant_eval::executor()?;
                let symbol = symbols.get_function_regular(function);
                let result_type = symbol.ret_type?;
                if symbol
                    .attributes
                    .contains(&crate::ast::attribute::FuncAttribute::Cabi)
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
                                reason: format!("`{}` failed: {reason}", symbol.name),
                            }),
                            span,
                        );
                        None
                    }
                }
            }
            Self::ConvertScalar(value, target) => {
                let literal = value.evaluate_scalar(config, symbols, required)?;
                super::numeric::normalize_scalar(&literal, target, symbols)
                    .map(ConstantData::Scalar)
            }
            Self::Negated(value) => {
                let mut scalar = value.evaluate_scalar(config, symbols, required)?;
                if scalar.ty.is_empty() {
                    return None;
                }
                let CompileType::Base(base) = symbols.get_type(scalar.ty).unqualified() else {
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
                                                        "{reason} in constant expression"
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
                let CompileType::List(array) = symbols.get_type(ty).unqualified() else {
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
    let CompileType::Base(target) = symbols.get_type(ty).unqualified() else {
        return None;
    };
    let bits = target.bits();
    match target.data_type() {
        DataType::Integer => {
            let modulus = 1i128 << bits;
            let mut n = value.value.parse::<i128>().ok()? & (modulus - 1);
            if target.signed() && n >= 1i128 << (bits - 1) {
                n -= modulus;
            }
            Some(n.to_string())
        }
        DataType::Float => {
            let n = value.value.parse::<f64>().ok()?;
            let n = if bits == 32 { (n as f32) as f64 } else { n };
            n.is_finite().then(|| n.to_string())
        }
        DataType::Boolean => None,
    }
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
