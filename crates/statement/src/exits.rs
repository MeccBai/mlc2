use super::{ReturnStatement, Statement};
use crate::ast::symbols::StatementView;
use crate::ast::{config::Config, linear::build, symbols::Resolution};
use mlc_diagnostic::error::{CompileError, IllegalUseError};
use mlc_syntax::parser::out::{Span, Spanned, TempExpr};

impl super::StatementBuilder {
    pub(super) fn create_return(
        config: &mut Config,
        value: Option<Spanned<TempExpr>>,
        symbols: &mut dyn Resolution,
        context: Option<&dyn StatementView>,
        span: Span,
    ) -> Statement {
        let expected = match symbols
            .enclosing_return_type(context.map(|cx| cx as &dyn crate::ast::symbols::FlowContext))
        {
            Some(ty) => ty,
            None => {
                config.submit_error(
                    CompileError::IllegalUse(IllegalUseError::ReturnOutsideFunction),
                    span,
                );
                return Statement::Poison;
            }
        };
        let value = match (expected, value) {
            (Some(_), None) => {
                config.submit_error(
                    CompileError::IllegalUse(IllegalUseError::ReturnValueRequired),
                    span,
                );
                return Statement::Poison;
            }
            (None, Some(expr)) => {
                let value_span = expr.1;
                // A forwarded void call still runs and exits the current scope.
                if matches!(expr.0, TempExpr::Call { .. }) {
                    match build::resolve(config, expr, symbols, context) {
                        Ok(value) if value.ty.is_empty() => {
                            return match value.into_input(value_span) {
                                Ok(input) => Statement::AnonymousBlock(super::AnonymousBlock {
                                    statements: vec![
                                        Statement::Evaluate(input),
                                        Statement::ReturnBlock(ReturnStatement { value: None }),
                                    ],
                                }),
                                Err(e) => Statement::LoweringError(e),
                            };
                        }
                        Err(e) => return Statement::LoweringError(e),
                        _ => {}
                    }
                }
                config.submit_error(
                    CompileError::IllegalUse(IllegalUseError::UnexpectedReturnValue),
                    value_span,
                );
                return Statement::Poison;
            }
            (Some(expected), Some(value)) => {
                let span = value.1;
                let input = build::resolve_as(config, value, expected, symbols, context)
                    .and_then(|value| build::prepare(config, value, expected, span, symbols));
                match input {
                    Ok((input, _)) => Some(input),
                    Err(error) => return Statement::LoweringError(error),
                }
            }
            (None, None) => None,
        };
        Statement::ReturnBlock(ReturnStatement { value })
    }
}
