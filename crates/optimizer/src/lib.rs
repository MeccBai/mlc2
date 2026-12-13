//! Optimization passes over checked EIR.

use mlc_core::ast::{
    linear::{Callee, Expr, ExprInst, ExprResult, Intrinsic, LinearBody, Stmt, TempId},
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
        Stmt::Block(scope) => retain_scope(scope, keep),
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

fn visit_expressions(scope: &[Stmt], visit: &mut impl FnMut(Expr)) {
    for statement in scope {
        match statement {
            Stmt::Declare { initializer, .. } => visit(*initializer),
            Stmt::Assign { left, right, .. } => {
                visit(*left);
                visit(*right);
            }
            Stmt::Evaluate(expr) | Stmt::Return(Some(expr)) => visit(*expr),
            Stmt::If {
                condition,
                then_branch,
                else_branch,
            } => {
                visit(*condition);
                visit_expressions(then_branch, visit);
                if let Some(branch) = else_branch {
                    visit_expressions(branch, visit);
                }
            }
            Stmt::While { condition, body } => {
                visit(*condition);
                visit_expressions(body, visit);
            }
            Stmt::For {
                init,
                condition,
                execution,
                body,
            } => {
                for part in [init, execution].into_iter().flatten() {
                    visit_expressions(std::slice::from_ref(part.as_ref()), visit);
                }
                visit(*condition);
                visit_expressions(body, visit);
            }
            Stmt::Match { value, branches } => {
                visit(*value);
                for (pattern, body) in branches {
                    if let Some(pattern) = pattern {
                        visit(*pattern);
                    }
                    visit_expressions(body, visit);
                }
            }
            Stmt::VariantMatch {
                value,
                branches,
                default,
                ..
            } => {
                visit(*value);
                for (_, _, body) in branches {
                    visit_expressions(body, visit);
                }
                if let Some(body) = default {
                    visit_expressions(body, visit);
                }
            }
            Stmt::Block(body) => visit_expressions(body, visit),
            Stmt::Return(None) | Stmt::Break | Stmt::Continue | Stmt::SourcePosition(_) => {}
        }
    }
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
        visit_operands(instruction, &mut |operand| uses.extend(name(operand)));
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
            visit_operands(instruction, &mut |operand| {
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
        ExprInst::ShortCircuit { .. } | ExprInst::CheckNonZero { .. } => return None,
    })
}

fn visit_operands<'a>(instruction: &'a ExprInst, visit: &mut impl FnMut(&'a ExprResult)) {
    match instruction {
        ExprInst::Intrinsic { args, .. } | ExprInst::Initialize { values: args, .. } => {
            args.iter().for_each(visit);
        }
        ExprInst::Call { callee, args, .. } => {
            if let Callee::Indirect { pointer, .. } = callee {
                visit(pointer);
            }
            args.iter().for_each(visit);
        }
        ExprInst::Binary { left, right, .. } => {
            visit(left);
            visit(right);
        }
        ExprInst::IndexBase { source, .. }
        | ExprInst::DerefAddress { source, .. }
        | ExprInst::Prepare { source, .. }
        | ExprInst::Read { source, .. }
        | ExprInst::Copy { source, .. }
        | ExprInst::EnumPayload { source, .. }
        | ExprInst::RefCopy { source, .. }
        | ExprInst::Move { source, .. }
        | ExprInst::IndexAddress { index: source, .. }
        | ExprInst::MemberAddress { base: source, .. }
        | ExprInst::Unary { input: source, .. }
        | ExprInst::RefOf { place: source, .. }
        | ExprInst::MutRefOf { place: source, .. }
        | ExprInst::SubRef { place: source, .. }
        | ExprInst::InitializeUnion {
            payload: source, ..
        }
        | ExprInst::ShortCircuit {
            condition: source, ..
        }
        | ExprInst::CheckNonZero {
            divisor: source, ..
        } => visit(source),
        ExprInst::FunctionAddress { .. } | ExprInst::Todo { .. } => {}
    }
}

#[cfg(test)]
mod tests;
