//! Safety checks and runtime guards for lowered EIR.

mod moves;
pub use moves::borrow::carries;
pub use moves::borrow::return_sources;

use std::fmt;

use mlc_core::ast::{
    TypeIndex,
    builtins::Builtin,
    linear::{Callee, Expr, ExprInst, GlobalInitializers, Intrinsic, LinearBody, Stmt},
    types::{CompileType, TypeLookup},
};
use mlc_syntax::{operators::Operator, parser::out::Span};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(default, rename_all = "PascalCase", deny_unknown_fields)]
pub struct SafeConfig {
    pub integer_overflow: bool,
    pub division_by_zero: bool,
    pub array_bounds: bool,
    pub move_check: bool,
    pub lifetime_check: bool,
    pub borrow_check: bool,
}

impl Default for SafeConfig {
    fn default() -> Self {
        Self {
            integer_overflow: true,
            division_by_zero: true,
            array_bounds: true,
            move_check: true,
            lifetime_check: true,
            borrow_check: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SafetyErrorKind {
    UseAfterMove,
    BorrowConflict,
    PendingTask,
    LockedTransfer,
    InvalidUnlock,
    UnboundTask,
    ExpiredBorrow,
    EscapingStore,
    ArrayIndexOutOfBounds { index: i128, length: usize },
    ReferenceReturnWithoutSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SafetyError {
    pub kind: SafetyErrorKind,
    pub span: Span,
}

impl fmt::Display for SafetyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.kind {
            SafetyErrorKind::ArrayIndexOutOfBounds { index, length } => {
                return mlc_diagnostic::error::IllegalUseError::ArrayIndexOutOfBounds {
                    index,
                    length,
                }
                .fmt(f);
            }
            SafetyErrorKind::PendingTask => {
                "Async result must be unlocked on every path before leaving scope"
            }
            SafetyErrorKind::LockedTransfer => {
                "Cannot move, copy or overwrite a locked async result"
            }
            SafetyErrorKind::InvalidUnlock => {
                "Unlock requires a single definitely locked local async result"
            }
            SafetyErrorKind::UnboundTask => {
                "Bind the async result to a local variable and unlock it before leaving scope"
            }
            SafetyErrorKind::BorrowConflict => "Access conflicts with a live borrow",
            SafetyErrorKind::EscapingStore => {
                "Cannot store a reference to local storage outside the function"
            }
            SafetyErrorKind::ExpiredBorrow => "The borrowed value has gone out of scope",
            SafetyErrorKind::UseAfterMove => "Use of a moved value",
            SafetyErrorKind::ReferenceReturnWithoutSource => {
                "Returning a reference requires a source that outlives this function"
            }
        })
    }
}

impl std::error::Error for SafetyError {}

pub fn check(
    body: &LinearBody,
    safe: SafeConfig,
    result: Option<TypeIndex>,
    params: &[(TypeIndex, String)],
    receiver: Option<TypeIndex>,
    symbols: &dyn TypeLookup,
) -> Result<(), SafetyError> {
    check_array_indices(body, symbols)?;
    if safe.move_check {
        moves::check(body, symbols)?;
    }
    if safe.lifetime_check {
        check_reference_return(body, result, params, receiver, symbols)?;
    }
    moves::borrow::check(body, symbols, safe)?;
    Ok(())
}

pub fn check_globals(
    initializers: &GlobalInitializers,
    safe: SafeConfig,
    symbols: &dyn TypeLookup,
) -> Result<(), SafetyError> {
    check_array_indices(&initializers.body, symbols)?;
    if safe.move_check {
        moves::check_globals(initializers)?;
    }
    Ok(())
}

fn check_array_indices(body: &LinearBody, symbols: &dyn TypeLookup) -> Result<(), SafetyError> {
    for instruction in body.instruction_stream() {
        if let ExprInst::IndexAddress {
            owner,
            through_ref: false,
            constant_index: Some(index),
            index_span,
            ..
        } = instruction
            && let CompileType::List(array) = symbols.get_type(*owner).unqualified()
            && (*index < 0 || *index >= array.length as i128)
        {
            return Err(SafetyError {
                kind: SafetyErrorKind::ArrayIndexOutOfBounds {
                    index: *index,
                    length: array.length,
                },
                span: *index_span,
            });
        }
    }
    Ok(())
}

pub fn inject_array_checks(body: &mut LinearBody) {
    for instruction in body.instruction_stream_mut() {
        if let ExprInst::IndexAddress {
            through_ref: false,
            constant_index: None,
            check_bounds,
            ..
        } = instruction
        {
            *check_bounds = true;
        }
    }
}

/// Inserts guards immediately before each division or remainder. Both the guard and
/// the arithmetic instruction use the divisor already evaluated by its EIR range.
pub fn inject_division_checks(body: &mut LinearBody) {
    let mut checks = Vec::new();
    for expr in body.expressions() {
        let start = body.range(expr).start;
        let span = body.span(expr);
        let instructions = body.instructions(expr);
        for (offset, inst) in instructions.iter().enumerate() {
            if let ExprInst::Binary {
                op: Operator::Divide | Operator::Remainder,
                right,
                ..
            } = inst
                && !matches!(
                    instructions[..offset].last(),
                    Some(ExprInst::CheckNonZero { divisor, .. }) if divisor == right
                )
            {
                checks.push((
                    start + offset,
                    ExprInst::CheckNonZero {
                        divisor: right.clone(),
                        span,
                    },
                ));
            }
        }
    }
    body.insert_instructions_before(checks);
}

fn check_reference_return(
    body: &LinearBody,
    result: Option<TypeIndex>,
    params: &[(TypeIndex, String)],
    receiver: Option<TypeIndex>,
    symbols: &dyn TypeLookup,
) -> Result<(), SafetyError> {
    let is_ref = |ty: TypeIndex| !ty.is_empty() && ty.is_ref(symbols);
    if !result.is_some_and(|ty| is_ref(ty) && !ty.is_resource(symbols))
        || params
            .iter()
            .any(|(ty, _)| is_ref(*ty) || carries(*ty, symbols))
        || receiver.is_some_and(is_ref)
    {
        return Ok(());
    }
    let has_alloc = body.instruction_stream().iter().any(|inst| {
        matches!(
            inst,
            ExprInst::Intrinsic {
                op: Intrinsic::Alloc { .. },
                ..
            } | ExprInst::Call {
                callee: Callee::Builtin(Builtin::Alloc | Builtin::NullAlloc),
                ..
            }
        )
    });
    if !has_alloc && let Some(expr) = first_return(body, body.statements()) {
        return Err(SafetyError {
            kind: SafetyErrorKind::ReferenceReturnWithoutSource,
            span: body.span(expr),
        });
    }
    Ok(())
}

fn first_return(body: &LinearBody, stmts: &[Stmt]) -> Option<Expr> {
    stmts.iter().find_map(|stmt| match stmt {
        Stmt::Return(Some(expr))
            if !matches!(body.instructions(*expr), [.., ExprInst::Todo { .. }]) =>
        {
            Some(*expr)
        }
        Stmt::If {
            then_branch,
            else_branch,
            ..
        } => first_return(body, then_branch)
            .or_else(|| first_return(body, else_branch.as_deref().unwrap_or_default())),
        Stmt::While { body: stmts, .. } | Stmt::For { body: stmts, .. } | Stmt::Block(stmts) => {
            first_return(body, stmts)
        }
        Stmt::Match { branches, .. } => branches
            .iter()
            .find_map(|(_, stmts)| first_return(body, stmts)),
        Stmt::VariantMatch {
            branches, default, ..
        } => branches
            .iter()
            .find_map(|(_, _, stmts)| first_return(body, stmts))
            .or_else(|| first_return(body, default.as_deref().unwrap_or_default())),
        _ => None,
    })
}

#[cfg(test)]
mod tests;
