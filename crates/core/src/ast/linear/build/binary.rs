use super::*;
use crate::ast::types::{CompileType, base_type::DataType};
use crate::infer::constant_value::check_integer_range;

pub(super) fn resolve_binary(
    config: &mut Config,
    operands: Vec<Spanned<TempExpr>>,
    operators: Vec<Operator>,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    let mut operands = operands
        .into_iter()
        .map(|operand| {
            let at = operand.1;
            resolve(config, operand, symbols, context).map(|value| (value, at))
        })
        .collect::<Result<Vec<_>, _>>()?;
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

    let integers = operands
        .iter()
        .filter(|(operand, _)| !operand.ty.is_empty() && operand.ty.is_integer(symbols));
    let target = integers
        .clone()
        .find(|(operand, _)| operand.constant.is_none())
        .or_else(|| integers.clone().next())
        .map(|(operand, _)| operand.ty);
    if let Some(target) = target {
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
