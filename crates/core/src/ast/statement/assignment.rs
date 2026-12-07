use super::Statement;
use crate::ast::{
    config::Config,
    linear::build,
    symbols::{Resolution, StatementContext},
};
use crate::parser::out::{Span, Spanned, TempExpr};
use mlc_syntax::operators::Operator;

impl Statement {
    pub(super) fn create_assignment(
        config: &mut Config,
        target: Spanned<TempExpr>,
        value: Spanned<TempExpr>,
        symbols: &mut dyn Resolution,
        context: Option<&StatementContext>,
        span: Span,
        compound: Option<Operator>,
    ) -> Self {
        let (variable, target_type) = match build::place(config, target, symbols, context, span) {
            Ok(place) => place,
            Err(error) => return Self::LoweringError(error),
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
            Ok(value) => Self::Assignment(super::Assignment {
                variable,
                value,
                target_type,
            }),
            Err(error) => Self::LoweringError(error),
        }
    }
}
