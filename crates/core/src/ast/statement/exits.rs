use super::{ReturnStatement, Statement};
use crate::ast::{
    config::Config,
    expression::Expression,
    symbols::Resolution,
    symbols::{EnumBool, StatementContext, SymbolTable},
};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::{Span, Spanned, TempExpr};

impl Statement {
    pub(super) fn create_return(
        config: &mut Config,
        value: Option<Spanned<TempExpr>>,
        symbols: &mut dyn Resolution,
        context: Option<&StatementContext>,
        span: Span,
    ) -> Self {
        let expected = match context.map(|context| context.belong()) {
            Some(EnumBool::False(index)) if !index.is_empty() => {
                symbols.get_function_regular(*index).ret_type
            }
            Some(EnumBool::True(index)) if !index.is_empty() => {
                symbols.get_interface_regular(*index).ret_type
            }
            _ => {
                config.submit_error(
                    CompileError::IllegalUse(IllegalUseError::ReturnOutsideFunction),
                    span,
                );
                return Self::Poison;
            }
        };
        let value_span = value.as_ref().map_or(span, |value| value.1);
        let value = value.map(|value| Expression::new(config, value, symbols, context));
        if config.is_poisoned() {
            return Self::Poison;
        }
        match (expected, &value) {
            (Some(_), None) => config.submit_error(
                CompileError::IllegalUse(IllegalUseError::ReturnValueRequired),
                span,
            ),
            (None, Some(_)) => config.submit_error(
                CompileError::IllegalUse(IllegalUseError::UnexpectedReturnValue),
                value_span,
            ),
            (Some(expected), Some(value)) => {
                if !crate::TypeInfer::new(config, symbols).check(
                    value,
                    expected,
                    crate::infer::CheckMode::Return,
                    value_span,
                ) {
                    return Self::Poison;
                }
            }
            _ => {}
        }
        if config.is_poisoned() {
            return Self::Poison;
        }
        let value = match value
            .as_ref()
            .map(|value| crate::ast::linear::build::checked(value, symbols, expected))
            .transpose()
        {
            Ok(value) => value,
            Err(error) => return Self::LoweringError(error),
        };
        Self::ReturnBlock(ReturnStatement { value })
    }
}
