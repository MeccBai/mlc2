use crate::{Diagnostics, Host, scalar};
use mlc_diagnostic::error::{CompileError, IllegalUseError};
use mlc_elir::{ConstantData, ElirError, InfixStep, infix_steps};
use mlc_syntax::{operators::Operator, parser::out::Span};
use mlc_type::DataType;
/// The materialization boundary for consumers requiring a constant value.
/// Typed recipes can be replaced by a richer evaluator without changing callers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConstantValue<M: Host> {
    Immediate(ConstantData<M::TypeIndex, M::ConstValue>),
    If(Box<Self>, Box<[Option<Self>; 2]>),
    Match(
        Box<Self>,
        Vec<(
            Option<ConstantData<M::TypeIndex, M::ConstValue>>,
            Option<Self>,
        )>,
    ),
    // A local const initialized by the CTFE worker has no host value yet.
    Deferred,
    BuiltinUnary {
        kind: mlc_builtin::Builtin,
        value: Box<Self>,
        ty: M::TypeIndex,
    },
    StringOperation {
        kind: mlc_builtin::Builtin,
        values: Vec<Self>,
        ty: M::TypeIndex,
        span: Span,
    },
    BitPattern(Box<Self>, M::TypeIndex),
    BitNot(Box<Self>),
    Call {
        function: M::FuncIndex,
        arguments: Vec<(Span, Self)>,
        span: Span,
    },
    ConvertScalar(Box<Self>, M::TypeIndex),
    Negated(Box<Self>),
    Infix(Vec<Self>, Vec<Operator>),
    Aggregate(M::TypeIndex, bool, Vec<Self>),
    Field(Box<Self>, usize),
    Index(Box<Self>, Box<Self>, Span),
}

impl<M: Host> ConstantValue<M> {
    pub fn is_inline(&self) -> bool {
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

    pub fn materialize(
        self,
        config: &mut M::Config,
        symbols: &M::Symbols<'_>,
    ) -> Option<ConstantData<M::TypeIndex, M::ConstValue>> {
        self.evaluate(config, symbols, None)
    }

    pub fn evaluate(
        self,
        config: &mut M::Config,
        symbols: &M::Symbols<'_>,
        required: Option<Span>,
    ) -> Option<ConstantData<M::TypeIndex, M::ConstValue>> {
        match self {
            Self::Immediate(value) => Some(value),
            Self::If(test, branches) => {
                let ConstantData::Scalar(value) = test.evaluate(config, symbols, required)? else {
                    return None;
                };
                let [yes, no] = *branches;
                let selected = if matches!(M::literal(&value), "true" | "1") {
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
                use mlc_builtin::Builtin;
                let value = match (kind, value.evaluate(config, symbols, required)?) {
                    (Builtin::ConstCStr | Builtin::StrAsPtr, ConstantData::String(text)) => {
                        return Some(ConstantData::StringPointer(text));
                    }
                    (Builtin::StrLen, ConstantData::String(text)) => text.len().to_string(),
                    (Builtin::StrFirstByte, ConstantData::String(text)) => {
                        scalar::first_byte(&text).to_string()
                    }
                    (Builtin::Cast, ConstantData::Scalar(value)) => {
                        cast_scalar::<M>(value, ty, symbols)?
                    }
                    _ => return None,
                };
                Some(ConstantData::Scalar(M::scalar(ty, value)))
            }
            Self::StringOperation {
                kind,
                values,
                ty,
                span,
            } => {
                use mlc_builtin::Builtin;
                let values = values
                    .into_iter()
                    .map(|value| value.evaluate(config, symbols, required))
                    .collect::<Option<Vec<_>>>()?;
                let index = |value: &M::ConstValue| M::literal(value).parse::<usize>().ok();
                match (kind, values.as_slice()) {
                    (Builtin::StrEq, [ConstantData::String(left), ConstantData::String(right)]) => {
                        Some(ConstantData::Scalar(M::scalar(
                            ty,
                            (left == right).to_string(),
                        )))
                    }
                    (Builtin::StrAt, [ConstantData::String(text), ConstantData::Scalar(at)]) => {
                        index(at)
                            .and_then(|at| text.as_bytes().get(at))
                            .map(|byte| ConstantData::Scalar(M::scalar(ty, byte.to_string())))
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
                let base = M::base(symbols, M::literal_type(&input))?;
                let input = M::literal(&input);
                let bits = base.bits();
                let value = match base.data_type() {
                    DataType::Boolean => input.to_owned(),
                    DataType::Integer => {
                        ((input.parse::<i128>().ok()? as u128) & ((1u128 << bits) - 1)).to_string()
                    }
                    DataType::Float => scalar::float_bits(input, base)?.to_string(),
                };
                Some(ConstantData::Scalar(M::scalar(ty, value)))
            }
            Self::BitNot(value) => {
                let scalar = value.evaluate_scalar(config, symbols, required)?;
                let ty = M::literal_type(&scalar);
                let value = M::literal(&scalar);
                let base = M::base(symbols, ty)?;
                let value = match base.data_type() {
                    DataType::Boolean => match value {
                        "true" => "false".into(),
                        "false" => "true".into(),
                        _ => return None,
                    },
                    DataType::Integer => {
                        (!value.parse::<i128>().ok()? & ((1i128 << base.bits()) - 1)).to_string()
                    }
                    _ => return None,
                };
                Some(ConstantData::Scalar(M::scalar(ty, value)))
            }
            Self::Call {
                function,
                arguments,
                span,
            } => {
                let executor = crate::executor::<M>()?;
                let symbol = M::resolve(symbols, function)?;
                let result_type = symbol.result_type;
                if symbol.uses_c_abi {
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
                let request = crate::CtfeCall::<M> {
                    function,
                    name: symbol.name,
                    result_type,
                    arguments: &values,
                    span,
                };
                match executor.ctfe_call(request, symbols, config) {
                    Ok(value) => value,
                    Err(reason) => {
                        let error = if reason.is_empty() {
                            IllegalUseError::ConstantEvaluation { reason }
                        } else if mlc_syntax::language::is_macro_diagnostic(symbol.name) {
                            IllegalUseError::MacroDiagnostic { message: reason }
                        } else {
                            IllegalUseError::ConstantEvaluation {
                                reason: format!("`{}` failed: {reason}", symbol.name),
                            }
                        };
                        config.submit_error(CompileError::IllegalUse(error), span);
                        None
                    }
                }
            }
            Self::ConvertScalar(value, target) => {
                let literal = value.evaluate_scalar(config, symbols, required)?;
                M::normalize(&literal, target, symbols).map(ConstantData::Scalar)
            }
            Self::Negated(value) => {
                let scalar = value.evaluate_scalar(config, symbols, required)?;
                let ty = M::literal_type(&scalar);
                let base = M::base(symbols, ty)?;
                let scalar = M::literal(&scalar);
                let value = match base.data_type() {
                    DataType::Integer => scalar.parse::<i128>().ok()?.checked_neg()?.to_string(),
                    DataType::Float if base.bits() == 32 => {
                        (-scalar.parse::<f32>().ok()?).to_string()
                    }
                    DataType::Float => (-scalar.parse::<f64>().ok()?).to_string(),
                    DataType::Boolean => return None,
                };
                Some(ConstantData::Scalar(M::scalar(ty, value)))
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
                            values.push(super::arithmetic::arithmetic::<M>(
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
                let index = M::literal(&index.evaluate_scalar(config, symbols, required)?)
                    .parse::<i128>()
                    .ok()?;
                let ConstantData::Array { ty, values } =
                    base.evaluate(config, symbols, required)?
                else {
                    return None;
                };
                let length = M::array_len(symbols, ty)?;
                if index < 0 || index >= length as i128 {
                    config.submit_error(
                        CompileError::IllegalUse(IllegalUseError::ArrayIndexOutOfBounds {
                            index,
                            length,
                        }),
                        span,
                    );
                    return None;
                }
                values.into_iter().nth(index as usize)
            }
        }
    }

    pub fn scalar(self, config: &mut M::Config, symbols: &M::Symbols<'_>) -> Option<M::ConstValue> {
        self.evaluate_scalar(config, symbols, None)
    }

    fn evaluate_scalar(
        self,
        config: &mut M::Config,
        symbols: &M::Symbols<'_>,
        required: Option<Span>,
    ) -> Option<M::ConstValue> {
        match self.evaluate(config, symbols, required)? {
            ConstantData::Scalar(value) => Some(value),
            _ => None,
        }
    }
}

fn cast_scalar<M: Host>(
    value: M::ConstValue,
    ty: M::TypeIndex,
    symbols: &M::Symbols<'_>,
) -> Option<String> {
    let target = M::base(symbols, ty)?;
    let source = M::base(symbols, M::literal_type(&value))?;
    scalar::Number::parse(M::literal(&value), source)?.cast(target)
}

pub fn check_arithmetic<M: Host>(
    config: &mut M::Config,
    operand: impl Fn(usize) -> (Option<ConstantValue<M>>, Span),
    operators: &[Operator],
    symbols: &M::Symbols<'_>,
) -> Result<(), ElirError> {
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
    let mut stack: Vec<(Option<ConstantValue<M>>, Span)> = Vec::new();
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
                            return Err(ElirError { span });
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

pub fn reject_zero_divisor<M: Host>(
    config: &mut M::Config,
    op: &Operator,
    recipe: Option<&ConstantValue<M>>,
    span: Span,
    symbols: &M::Symbols<'_>,
) -> Result<(), ElirError> {
    if !matches!(op, Operator::Divide | Operator::Remainder) {
        return Ok(());
    }
    let Some(recipe) = recipe.filter(|recipe| recipe.is_inline()) else {
        return Ok(());
    };
    let literal = recipe.clone().scalar(config, symbols);
    if config.is_poisoned() {
        return Err(ElirError { span });
    }
    if let Some(literal) = literal
        && let Some(base) = M::base(symbols, M::literal_type(&literal))
    {
        if base.data_type() == DataType::Integer && M::literal(&literal).parse::<i128>() == Ok(0) {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::DivisionByZero),
                span,
            );
            return Err(ElirError { span });
        }
    }
    Ok(())
}
