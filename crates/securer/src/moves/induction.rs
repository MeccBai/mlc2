//! Prove that a simple loop indexes a different element on each iteration.

use mlc_semantic::ast::{
    TypeIndex,
    linear::{Expr, ExprInst, ExprResult, LinearBody, Stmt, TempId, VariableId},
    types::TypeLookup,
};
use mlc_syntax::operators::Operator;

#[derive(Clone, Copy)]
pub(super) struct Counter<'a> {
    pub loop_condition: Expr,
    pub binding: &'a VariableId,
}

pub(super) fn prove<'a>(
    body: &'a LinearBody,
    symbols: &dyn TypeLookup,
    condition: Expr,
    statements: &[Stmt],
    step: Option<&Stmt>,
) -> Option<Counter<'a>> {
    // A strict upper bound representable in the counter's type prevents i + 1
    // from wrapping. The upper bound itself may change between iterations.
    let (ops, left, bound) = binary(body, condition, Operator::Less)?;
    let ExprResult::Variable { id: binding, .. } = original(ops, left) else {
        return None;
    };
    let bound_type = result_type(original(ops, bound))?;
    if !binding.ty.is_integer(symbols)
        || symbols.get_type(binding.ty).unqualified(symbols)
            != symbols.get_type(bound_type).unqualified(symbols)
    {
        return None;
    }

    // Accept either a for-step or a final straight-line while-body assignment.
    // Reject control flow in the prefix so no path can skip the increment.
    let (step, prefix) = match step {
        Some(step) => (step, statements),
        None => statements.split_last()?,
    };
    let Stmt::Assign { left, right, .. } = step else {
        return None;
    };
    if !is_binding(body.result(*left), binding) {
        return None;
    }
    let (ops, left, one) = binary(body, *right, Operator::Add)?;
    if !is_binding(original(ops, left), binding)
        || super::constant_index(original(ops, one)) != Some(1)
    {
        return None;
    }

    // Counter identity would become unreliable if another assignment or a
    // reference to its storage could change it before an indexed use.
    if !prefix.iter().all(|stmt| match stmt {
        Stmt::SourcePosition(_) | Stmt::Declare { .. } | Stmt::Evaluate(_) => true,
        Stmt::Assign { left, .. } => !is_binding(body.result(*left), binding),
        _ => false,
    }) || body.instruction_stream().iter().any(|inst| {
        matches!(inst,
            ExprInst::RefOf { place, .. } | ExprInst::MutRefOf { place, .. }
            if is_binding(place, binding))
    }) {
        return None;
    }

    Some(Counter {
        loop_condition: condition,
        binding,
    })
}

fn is_binding(result: &ExprResult, binding: &VariableId) -> bool {
    matches!(result, ExprResult::Variable { id, .. } if id == binding)
}

fn binary(
    body: &LinearBody,
    expr: Expr,
    op: Operator,
) -> Option<(&[ExprInst], &ExprResult, &ExprResult)> {
    let (last, instructions) = body.instructions(expr).split_last()?;
    let ExprInst::Binary {
        dst,
        left,
        right,
        op: actual,
        ..
    } = last
    else {
        return None;
    };
    (*actual == op && result_id(body.result(expr)) == Some(*dst)).then_some((
        instructions,
        left,
        right,
    ))
}

fn result_id(result: &ExprResult) -> Option<TempId> {
    match result {
        ExprResult::Value(id) => Some(*id),
        ExprResult::TypedValue(id) => Some(id.id),
        _ => None,
    }
}

fn original<'a>(instructions: &'a [ExprInst], mut result: &'a ExprResult) -> &'a ExprResult {
    for inst in instructions.iter().rev() {
        if let ExprInst::Read { dst, source } = inst
            && result_id(result) == Some(*dst)
        {
            result = source;
        }
    }
    result
}

fn result_type(result: &ExprResult) -> Option<TypeIndex> {
    match result {
        ExprResult::Variable { id, .. } | ExprResult::Global { id, .. } => Some(id.ty),
        ExprResult::Const { literal, .. }
        | ExprResult::ConstantData {
            value: mlc_semantic::ast::linear::ConstantData::Scalar(literal),
            ..
        } => Some(literal.ty),
        ExprResult::TypedPlace(id) | ExprResult::TypedValue(id) => Some(id.ty),
        _ => None,
    }
}
