use super::*;
use crate::ast::operand::{InfixStep, infix_steps};
use crate::ast::types::{CompileType, base_type::DataType};
use crate::infer::constant_value::check_integer_range;

pub(super) fn resolve_binary(
    config: &mut Config,
    operands: Vec<Spanned<TempExpr>>,
    operators: Vec<Operator>,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
    compound_target: Option<TypeIndex>,
) -> Result<ResolvedOperand, EirError> {
    let operands = operands
        .into_iter()
        .map(|operand| {
            let at = operand.1;
            let value = if let Some(target) = compound_target {
                resolve_compound_rhs(config, operand, target, symbols, context)
            } else {
                resolve(config, operand, symbols, context)
            };
            value.map(|value| (value, at))
        })
        .collect::<Result<Vec<_>, _>>()?;
    // Resolve each comparison independently of neighbouring arithmetic and logical operators.
    if (operators.len() > 1 && operators.iter().any(Operator::is_comparison))
        || operands
            .iter()
            .any(|(operand, _)| super::overload::unit(operand.ty, symbols))
    {
        return super::overload::infix(config, operands, &operators, symbols, context);
    }
    resolve_native(config, operands, operators, span, symbols, compound_target)
}

pub(super) fn resolve_native(
    config: &mut Config,
    mut operands: Vec<(ResolvedOperand, Span)>,
    operators: Vec<Operator>,
    span: Span,
    symbols: &mut dyn Resolution,
    compound_target: Option<TypeIndex>,
) -> Result<ResolvedOperand, EirError> {
    for (operand, _) in &operands {
        if operand.ty.is_empty() || operand.initializer {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::CannotInferType),
                span,
            );
            continue;
        }
        let error = match symbols.get_type(operand.ty).unqualified() {
            CompileType::Function(_) => IllegalUseError::InvalidFunctionPointerOperation,
            CompileType::Str => IllegalUseError::InvalidStringOperation,
            CompileType::Ref(_) => IllegalUseError::CannotInferType,
            _ => continue,
        };
        config.submit_error(CompileError::IllegalUse(error), span);
    }
    if config.is_poisoned() {
        return Err(EirError { span });
    }

    if let Some(target) = compound_target {
        let recipe = operands
            .iter()
            .map(|(operand, _)| operand.constant.clone())
            .collect::<Option<Vec<_>>>()
            .map(|values| ConstantValue::Infix(values, operators.clone()));
        if let Some(literal) = recipe.and_then(|recipe| recipe.scalar(config, symbols)) {
            return Ok(scalar_constant(literal, span));
        }
        operands = operands
            .into_iter()
            .map(|(operand, at)| {
                normalize_compound_operand(config, operand, target, at, symbols)
                    .map(|value| (value, at))
            })
            .collect::<Result<_, _>>()?;
    }

    if operators.iter().any(Operator::is_comparison) {
        // Unsuffixed literals start as i32. Widen before lowering so LLVM never
        // truncates a large literal before extending it for the comparison.
        for (operand, at) in &mut operands {
            if let Some(ConstantValue::Immediate(ConstantData::Scalar(literal))) = &operand.constant
                && let CompileType::Base(base) = symbols.get_type(literal.ty).unqualified()
                && base.data_type() == DataType::Integer
                && base.bits() == 32
                && base.signed()
                && let Ok(value) = literal.value.parse::<i128>()
                && i32::try_from(value).is_err()
            {
                let target = symbols.get_base(DataType::Integer, 64, value <= i64::MAX as i128);
                if !check_integer_range(value, target, config, symbols, *at) {
                    return Err(EirError { span: *at });
                }
                *operand = scalar_constant(
                    ConstValue {
                        ty: target,
                        value: literal.value.clone(),
                    },
                    *at,
                );
            }
        }
    }
    let integers = operands
        .iter()
        .filter(|(operand, _)| !operand.ty.is_empty() && operand.ty.is_integer(symbols));
    let target = integers
        .clone()
        .find(|(operand, _)| operand.constant.is_none())
        .or_else(|| integers.clone().next())
        .map(|(operand, _)| operand.ty);
    if let Some(target) = target
        && !operators.iter().any(Operator::is_comparison)
    {
        let target = target.with_immutability(false, symbols);
        for (operand, at) in &mut operands {
            if operand.ty.is_empty()
                || !operand.ty.is_integer(symbols)
                || operand.ty.with_immutability(false, symbols) == target
            {
                continue;
            }
            let Some(recipe) = operand.constant.take() else {
                continue;
            };
            let Some(mut literal) = recipe.scalar(config, symbols) else {
                if config.is_poisoned() {
                    return Err(EirError { span: *at });
                }
                continue;
            };
            if let Ok(value) = literal.value.parse::<i128>() {
                if !check_integer_range(value, target, config, symbols, *at) {
                    return Err(EirError { span: *at });
                }
                literal.ty = target;
                operand.ty = target.with_immutability(true, symbols);
                operand.source = Some(OperandSource::Result {
                    value: ExprResult::Const {
                        literal: literal.clone(),
                        span: *at,
                    },
                    span: *at,
                });
            }
            operand.constant = Some(ConstantValue::Immediate(ConstantData::Scalar(literal)));
        }
    }
    if operators.iter().any(|op| matches!(
        op,
        Operator::Add | Operator::Subtract | Operator::Multiply | Operator::Divide | Operator::Remainder
    )) {
        check_arithmetic(config, &operands, &operators, symbols)?;
    }
    let ty = if operators
        .iter()
        .rev()
        .min_by_key(|op| op.precedence())
        .is_some_and(|op| op.changes_binary_result_type())
    {
        symbols.get_base(DataType::Boolean, 1, false)
    } else {
        operands.first().ok_or(EirError { span })?.0.ty
    };
    let mut sources = Vec::with_capacity(operands.len());
    let mut recipes = Vec::with_capacity(operands.len());
    for (mut operand, at) in operands {
        recipes.push(operand.constant.take());
        sources.push(operand.into_input(at)?.source);
    }
    let constant = recipes
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .map(|recipes| ConstantValue::Infix(recipes, operators.clone()));
    let mut result = ResolvedOperand::value(
        OperandSource::Composite {
            operands: sources,
            operators,
            span,
        },
        ty,
    );
    result.constant = constant;
    crate::ast::semantic::value(config, symbols, span, ty, "variable", None);
    Ok(result)
}

fn check_arithmetic(
    config: &mut Config,
    operands: &[(ResolvedOperand, Span)],
    operators: &[Operator],
    symbols: &dyn Resolution,
) -> Result<(), EirError> {
    let mut stack: Vec<(Option<ConstantValue>, Span)> = Vec::new();
    for step in infix_steps(operators) {
        match step {
            InfixStep::Operand(index) => {
                let (operand, span) = &operands[index];
                stack.push((operand.constant.clone(), *span));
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

pub(super) fn reject_zero_divisor(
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
        && let CompileType::Base(base) = symbols.get_type(literal.ty).unqualified()
    {
        if base.data_type() == DataType::Integer && literal.value.parse::<i128>() == Ok(0) {
            return Err(illegal(config, IllegalUseError::DivisionByZero, span));
        }
    }
    Ok(())
}

pub(super) fn compound_rhs(
    config: &mut Config,
    value: Spanned<TempExpr>,
    target: TypeIndex,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    let span = value.1;
    let value = resolve_compound_rhs(config, value, target, symbols, context)?;
    normalize_compound_operand(config, value, target, span, symbols)
}

fn resolve_compound_rhs(
    config: &mut Config,
    (expr, span): Spanned<TempExpr>,
    target: TypeIndex,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    match expr {
        TempExpr::Group(value) => {
            let mut operand = resolve_compound_rhs(config, *value, target, symbols, context)?;
            if let Some(source) = &mut operand.source {
                source.set_span(span);
            }
            Ok(operand)
        }
        TempExpr::Binary {
            operands,
            operators,
        } if operators != [Operator::Index] => resolve_binary(
            config,
            operands,
            operators,
            span,
            symbols,
            context,
            Some(target),
        ),
        expr => resolve(config, (expr, span), symbols, context),
    }
}

fn normalize_compound_operand(
    config: &mut Config,
    value: ResolvedOperand,
    target: TypeIndex,
    span: Span,
    symbols: &dyn Resolution,
) -> Result<ResolvedOperand, EirError> {
    let actual = value.ty;
    if let Some(literal) = value
        .constant
        .clone()
        .and_then(|recipe| recipe.scalar(config, symbols))
    {
        let (input, constant) = prepare(
            config,
            scalar_constant(literal, span),
            target,
            span,
            symbols,
        )?;
        let mut value = ResolvedOperand::value(input.source, target);
        value.constant = constant;
        return Ok(value);
    }
    if config.is_poisoned() {
        return Err(EirError { span });
    }
    if actual.is_empty()
        || symbols.get_type(actual).unqualified() != symbols.get_type(target).unqualified()
    {
        return Err(illegal(
            config,
            IllegalUseError::TypeMismatched {
                expected: target.format(symbols),
                found: if actual.is_empty() {
                    "void".into()
                } else {
                    actual.format(symbols)
                },
            },
            span,
        ));
    }
    Ok(value)
}
