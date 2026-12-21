use super::{ReturnStatement, Statement};
use crate::ast::{
    config::Config,
    linear::build,
    symbols::Resolution,
    symbols::{EnumBool, StatementContext, SymbolTable},
};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::{Span, Spanned, TempExpr};

impl Statement {
    pub(in crate::ast) fn enclosing_return_type(
        context: Option<&StatementContext>,
        symbols: &dyn Resolution,
    ) -> Option<Option<crate::ast::TypeIndex>> {
        match context.map(|context| context.belong()) {
            Some(EnumBool::False(index)) if !index.is_empty() => {
                Some(symbols.get_function_regular(*index).ret_type)
            }
            Some(EnumBool::True(index)) if !index.is_empty() => {
                Some(symbols.get_interface_regular(*index).ret_type)
            }
            _ => None,
        }
    }

    pub(super) fn create_return(
        config: &mut Config,
        value: Option<Spanned<TempExpr>>,
        symbols: &mut dyn Resolution,
        context: Option<&StatementContext>,
        span: Span,
    ) -> Self {
        let expected = match Self::enclosing_return_type(context, symbols) {
            Some(ty) => ty,
            None => {
                config.submit_error(
                    CompileError::IllegalUse(IllegalUseError::ReturnOutsideFunction),
                    span,
                );
                return Self::Poison;
            }
        };
        let value = match (expected, value) {
            (Some(_), None) => {
                config.submit_error(
                    CompileError::IllegalUse(IllegalUseError::ReturnValueRequired),
                    span,
                );
                return Self::Poison;
            }
            (None, Some(expr)) => {
                let value_span = expr.1;
                // A forwarded void call still runs and exits the current scope.
                if matches!(expr.0, TempExpr::Call { .. }) {
                    match build::resolve(config, expr, symbols, context) {
                        Ok(value) if value.ty.is_empty() => {
                            return match value.into_input(value_span) {
                                Ok(input) => Self::AnonymousBlock(super::AnonymousBlock {
                                    statements: vec![
                                        Self::Evaluate(input),
                                        Self::ReturnBlock(ReturnStatement { value: None }),
                                    ],
                                }),
                                Err(e) => Self::LoweringError(e),
                            };
                        }
                        Err(e) => return Self::LoweringError(e),
                        _ => {}
                    }
                }
                config.submit_error(
                    CompileError::IllegalUse(IllegalUseError::UnexpectedReturnValue),
                    value_span,
                );
                return Self::Poison;
            }
            (Some(expected), Some(value)) => {
                let span = value.1;
                let input = build::resolve_as(config, value, expected, symbols, context)
                    .and_then(|value| build::prepare(config, value, expected, span, symbols));
                match input {
                    Ok((input, _)) => Some(input),
                    Err(error) => return Self::LoweringError(error),
                }
            }
            (None, None) => None,
        };
        Self::ReturnBlock(ReturnStatement { value })
    }
}
