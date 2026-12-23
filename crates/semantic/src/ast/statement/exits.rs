use super::{ReturnStatement, Statement};
use crate::ast::symbols::StatementView;
use crate::ast::symbols::SymbolLookup;
use crate::ast::{
    config::Config,
    linear::build,
    symbols::Resolution,
    symbols::{EnumBool, SymbolTable},
};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::{Span, Spanned, TempExpr};

impl super::StatementBuilder {
    pub(in crate::ast) fn enclosing_return_type(
        context: Option<&dyn crate::ast::symbols::FlowContext>,
        symbols: &dyn SymbolLookup,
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
        context: Option<&dyn StatementView>,
        span: Span,
    ) -> Statement {
        let expected = match Self::enclosing_return_type(
            context.map(|cx| cx as &dyn crate::ast::symbols::FlowContext),
            symbols,
        ) {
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
