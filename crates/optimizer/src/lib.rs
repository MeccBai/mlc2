//! Optimization passes over checked ELIR.

use mlc_semantic::ast::ops::*;
use mlc_semantic::ast::{
    linear::{
        Expr, ExprInst, ExprResult, Intrinsic, LinearBody, Stmt, TempId, visitor::visit_expressions,
    },
    types::TypeLookup,
};
use mlc_syntax::operators::Operator;
use std::collections::HashMap;

/// Remove unreachable statements, discarded pure expressions and dead local values.
///
/// Run after checks and instrumentation so that diagnostics still see the original places and
/// inserted checks participate in instruction liveness.
pub fn eliminate_dead_code(body: &mut LinearBody, types: &dyn TypeLookup) {
    if body.statements().is_empty() {
        return;
    }

    let mut statements = std::mem::take(body.statements_mut());
    retain_scope(&mut statements, &mut |stmt| match stmt {
        Stmt::Evaluate(expr) => !is_pure(body, *expr),
        _ => true,
    });

    let mut uses = HashMap::new();
    visit_expressions(&statements, &mut |expr| {
        for name in variable_uses(body, expr) {
            *uses.entry(name).or_insert(0usize) += 1;
        }
    });
    loop {
        let mut changed = false;
        retain_scope(&mut statements, &mut |stmt| {
            let Stmt::Declare {
                binding,
                initializer,
            } = stmt
            else {
                return true;
            };
            if uses.get(binding.name.as_str()).copied().unwrap_or(0) != 0
                || binding.ty.has_res(types)
                || !is_pure(body, *initializer)
            {
                return true;
            }
            for name in variable_uses(body, *initializer) {
                *uses.get_mut(name).expect("counted variable use") -= 1;
            }
            changed = true;
            false
        });
        if !changed {
            break;
        }
    }

    let mut keep = vec![false; body.instruction_stream().len()];
    visit_expressions(&statements, &mut |expr| {
        mark_instructions(body, expr, &mut keep)
    });
    *body.statements_mut() = statements;
    body.retain_instructions(|index, _| keep[index]);
}

fn retain_scope(scope: &mut Vec<Stmt>, keep: &mut impl FnMut(&Stmt) -> bool) -> bool {
    let mut reachable = true;
    scope.retain_mut(|statement| {
        if !reachable || !keep(statement) {
            return false;
        }
        reachable = statement_falls_through(statement, keep);
        true
    });
    reachable
}

fn statement_falls_through(statement: &mut Stmt, keep: &mut impl FnMut(&Stmt) -> bool) -> bool {
    match statement {
        Stmt::Return(_) | Stmt::Break | Stmt::Continue => false,
        Stmt::ValueBlock { body: scope, .. } | Stmt::Block(scope) => retain_scope(scope, keep),
        Stmt::If {
            then_branch,
            else_branch,
            ..
        } => {
            let then_falls_through = retain_scope(then_branch, keep);
            let else_falls_through = else_branch
                .as_mut()
                .is_none_or(|branch| retain_scope(branch, keep));
            then_falls_through || else_falls_through
        }
        Stmt::While { body, .. } => {
            retain_scope(body, keep);
            true
        }
        Stmt::For {
            init,
            execution,
            body,
            ..
        } => {
            let initialized = retain_optional(init, keep);
            retain_scope(body, keep);
            retain_optional(execution, keep);
            initialized
        }
        Stmt::Match { branches, .. } => {
            let mut may_skip_branches = true;
            let mut branch_falls_through = false;
            for (pattern, body) in branches {
                may_skip_branches &= pattern.is_some();
                branch_falls_through |= retain_scope(body, keep);
            }
            may_skip_branches || branch_falls_through
        }
        Stmt::VariantMatch {
            branches, default, ..
        } => {
            let mut falls_through = default.as_mut().is_none_or(|body| retain_scope(body, keep));
            for (_, _, body) in branches {
                falls_through |= retain_scope(body, keep);
            }
            falls_through
        }
        _ => true,
    }
}

fn retain_optional(
    statement: &mut Option<Box<Stmt>>,
    keep: &mut impl FnMut(&Stmt) -> bool,
) -> bool {
    if statement.as_deref().is_some_and(|stmt| !keep(stmt)) {
        *statement = None;
    }
    statement
        .as_deref_mut()
        .is_none_or(|stmt| statement_falls_through(stmt, keep))
}

fn variable_uses(body: &LinearBody, expr: Expr) -> Vec<&str> {
    fn name(operand: &ExprResult) -> Option<&str> {
        match operand {
            ExprResult::Variable { id, .. } => Some(&id.name),
            _ => None,
        }
    }
    let mut uses = Vec::new();
    uses.extend(name(body.result(expr)));
    for instruction in body.instructions(expr) {
        instruction.visit_operands(|operand| uses.extend(name(operand)));
    }
    uses
}

fn is_pure(body: &LinearBody, expr: Expr) -> bool {
    body.instructions(expr).iter().all(|instruction| {
        matches!(instruction, ExprInst::ShortCircuit { .. }) || !has_effect(instruction)
    })
}

fn has_effect(instruction: &ExprInst) -> bool {
    // Preserve traps, opaque calls, memory effects, and access via potentially invalid pointers.
    !matches!(
        instruction,
        ExprInst::Binary { op, .. } if !matches!(op, Operator::Divide | Operator::Remainder)
    ) && !matches!(
        instruction,
        ExprInst::Intrinsic {
            op: Intrinsic::Cast { .. }
                | Intrinsic::StrLen
                | Intrinsic::StrPtr
                | Intrinsic::StrFromParts,
            ..
        } | ExprInst::Prepare { .. }
            | ExprInst::Unary { .. }
            | ExprInst::Read { .. }
            | ExprInst::Copy { .. }
            | ExprInst::RefOf { .. }
            | ExprInst::MutRefOf { .. }
            | ExprInst::SubRef { .. }
            | ExprInst::RefCopy { .. }
            | ExprInst::EnumPayload { .. }
            | ExprInst::FunctionAddress { .. }
            | ExprInst::Initialize { .. }
            | ExprInst::InitializeUnion { .. }
    )
}

fn mark_instructions(body: &LinearBody, expr: Expr, keep: &mut [bool]) {
    let temps = body.temp_range(expr);
    let mut live = vec![false; temps.len()];
    let start = temps.start;
    if let Some(temp) = temp_id(body.result(expr)) {
        live[temp.0 - start] = true;
    }
    for (index, instruction) in body.range(expr).zip(body.instructions(expr)).rev() {
        if has_effect(instruction)
            || destination(instruction).is_some_and(|temp| live[temp.0 - start])
        {
            keep[index] = true;
            // Copy writes a common short-circuit result from both branches. Marking the
            // destination live without killing it keeps every reaching definition.
            instruction.visit_operands(|operand| {
                if let Some(temp) = temp_id(operand) {
                    live[temp.0 - start] = true;
                }
            });
            if let ExprInst::IndexAddress { pointer, .. } = instruction {
                live[pointer.0 - start] = true;
            }
        }
    }
}

fn temp_id(operand: &ExprResult) -> Option<TempId> {
    match operand {
        ExprResult::Value(id) | ExprResult::Place(id) => Some(*id),
        ExprResult::TypedValue(id) | ExprResult::TypedPlace(id) => Some(id.id),
        _ => None,
    }
}

fn destination(instruction: &ExprInst) -> Option<TempId> {
    Some(match instruction {
        ExprInst::Intrinsic { dst, .. }
        | ExprInst::Todo { dst, .. }
        | ExprInst::IndexBase { dst, .. }
        | ExprInst::Prepare { dst, .. }
        | ExprInst::Read { dst, .. }
        | ExprInst::Copy { dst, .. }
        | ExprInst::Binary { dst, .. }
        | ExprInst::Call { dst, .. }
        | ExprInst::FunctionAddress { dst, .. }
        | ExprInst::Initialize { dst, .. }
        | ExprInst::InitializeUnion { dst, .. } => *dst,
        ExprInst::IndexAddress { dst, .. }
        | ExprInst::MemberAddress { dst, .. }
        | ExprInst::DerefAddress { dst, .. }
        | ExprInst::Unary { dst, .. }
        | ExprInst::EnumPayload { dst, .. }
        | ExprInst::RefOf { dst, .. }
        | ExprInst::MutRefOf { dst, .. }
        | ExprInst::SubRef { dst, .. }
        | ExprInst::RefCopy { dst, .. }
        | ExprInst::Move { dst, .. } => dst.id,
        ExprInst::ShortCircuit { .. } => return None,
    })
}

#[cfg(test)]
mod tests;
