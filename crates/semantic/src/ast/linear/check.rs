use crate::ast::{TypeIndex, types::CompilerTypes};
use crate::diagnostic::error::IllegalUseError;
use mlc_core::Storage;
use mlc_expression::projection::{self, UnaryError};
pub(in crate::ast) use projection::{MemberAccessError, index_projection, member_projection};

pub(super) fn validate_unary(
    op: &mlc_syntax::operators::Operator,
    ty: TypeIndex,
    writable: bool,
    initializer: bool,
    symbols: &dyn mlc_core::Lookup<CompilerTypes>,
) -> Result<(), IllegalUseError> {
    projection::validate_unary(op, ty, writable, initializer, symbols).map_err(|e| match e {
        UnaryError::InvalidAssignment => IllegalUseError::InvalidAssignment,
        UnaryError::InvalidFunctionPointerOperation => {
            IllegalUseError::InvalidFunctionPointerOperation
        }
        UnaryError::InvalidStringOperation => IllegalUseError::InvalidStringOperation,
        UnaryError::InvalidDereference => IllegalUseError::InvalidDereference,
    })
}
