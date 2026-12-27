//! Safety checks and runtime guards for lowered ELIR.

mod moves;
pub use moves::borrow::carries;

use std::fmt;

use mlc_semantic::ast::{
    linear::{ExprInst, GlobalInitializers, Intrinsic, LinearBody},
    types::{CompileType, TypeLookup},
};
use mlc_syntax::parser::out::Span;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(default, rename_all = "PascalCase", deny_unknown_fields)]
pub struct SafeConfig {
    pub divide: bool,
    pub array_bounds: bool,
}

impl Default for SafeConfig {
    fn default() -> Self {
        Self {
            divide: true,
            array_bounds: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SafetyErrorKind {
    UseAfterMove,
    MoveGlobal,
    MoveShared,
    BorrowConflict,
    PendingTask,
    LockedTransfer,
    InvalidUnlock,
    UnboundTask,
    ExpiredBorrow,
    EscapingStore,
    ArrayIndexOutOfBounds { index: i128, length: usize },
    ReturnContract,
    ReferenceReturnWithoutSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SafetyError {
    pub kind: SafetyErrorKind,
    pub span: Span,
}

impl fmt::Display for SafetyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !matches!(self.kind, SafetyErrorKind::ArrayIndexOutOfBounds { .. }) {
            f.write_str("[Safe] ")?;
        }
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
                "Cannot write a borrowed reference or a value containing one into external storage without a matching write contract"
            }
            SafetyErrorKind::ExpiredBorrow => "The borrowed value has gone out of scope",
            SafetyErrorKind::MoveShared => "Cannot move a resource through a shared reference",
            SafetyErrorKind::MoveGlobal => "Cannot move a resource out of global storage",
            SafetyErrorKind::UseAfterMove => "Use of a moved value",
            SafetyErrorKind::ReturnContract => {
                "Returned reference violates the return source contract"
            }
            SafetyErrorKind::ReferenceReturnWithoutSource => {
                "Returning a reference requires a source that outlives this function"
            }
        })
    }
}

impl std::error::Error for SafetyError {}

pub fn check(
    body: &LinearBody,
    symbols: &dyn mlc_semantic::ast::linear::CallLookup,
) -> Result<(), SafetyError> {
    check_array_indices(body, symbols)?;
    moves::check(body, symbols)?;
    moves::borrow::check(body, symbols)
}

pub fn check_globals(
    initializers: &GlobalInitializers,
    symbols: &dyn TypeLookup,
) -> Result<(), SafetyError> {
    check_array_indices(&initializers.body, symbols)?;
    moves::check_globals(initializers)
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
            && let CompileType::List(array) = symbols.get_type(*owner).unqualified(symbols)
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

#[cfg(test)]
mod tests;
