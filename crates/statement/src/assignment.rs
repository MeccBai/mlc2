use super::Statement;
use crate::ast::symbols::StatementView;
use crate::ast::{config::Config, linear::build, symbols::Resolution};
use mlc_syntax::operators::Operator;
use mlc_syntax::parser::out::{Span, Spanned, TempExpr};

impl super::StatementBuilder {
    pub(super) fn create_assignment(
        config: &mut Config,
        target: Spanned<TempExpr>,
        value: Spanned<TempExpr>,
        symbols: &mut dyn Resolution,
        context: Option<&dyn StatementView>,
        span: Span,
        compound: Option<Operator>,
    ) -> Statement {
        let (variable, target_type) = match build::place(config, target, symbols, context, span) {
            Ok(place) => place,
            Err(error) => return Statement::LoweringError(error),
        };
        let value_span = value.1;
        let result = if let Some(op) = compound {
            build::compound_value(
                config,
                &variable,
                target_type,
                op,
                value,
                symbols,
                context,
                span,
            )
        } else {
            build::resolve_as(config, value, target_type, symbols, context)
                .and_then(|value| build::prepare(config, value, target_type, value_span, symbols))
                .map(|(input, _)| input)
        };
        match result {
            Ok(value) => Statement::Assignment(super::Assignment {
                variable,
                value,
                target_type,
            }),
            Err(error) => Statement::LoweringError(error),
        }
    }
}
