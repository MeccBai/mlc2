use super::{EirError, ExprInst, LinearBody};
use crate::ast::{Config, TypeIndex, symbols::Resolution, types::CompileType};
use crate::diagnostic::error::{CompileError, IllegalUseError};

pub(in crate::ast) fn check(
    body: &LinearBody,
    result: Option<TypeIndex>,
    params: &[(TypeIndex, String)],
    receiver: Option<TypeIndex>,
    config: &mut Config,
    symbols: &dyn Resolution,
) -> Result<(), EirError> {
    let Some(returned) = body.first_value_return else {
        return Ok(());
    };
    let borrowed = |ty: TypeIndex| {
        !ty.is_empty()
            && matches!(symbols.get_type(ty).unqualified(), CompileType::Ref(reference) if !reference.ownership)
    };
    if !result.is_some_and(borrowed)
        || params.iter().any(|(ty, _)| borrowed(*ty))
        || receiver.is_some_and(borrowed)
    {
        return Ok(());
    }
    let has_source = body
        .instruction_stream()
        .iter()
        .any(|instruction| match instruction {
            ExprInst::Call { result_type, .. } | ExprInst::Intrinsic { result_type, .. } => {
                result_type.is_some_and(borrowed)
            }
            _ => false,
        });
    if has_source {
        return Ok(());
    }
    let span = body.span(returned);
    config.submit_error(
        CompileError::IllegalUse(IllegalUseError::ReferenceReturnWithoutSource),
        span,
    );
    Err(EirError { span })
}
