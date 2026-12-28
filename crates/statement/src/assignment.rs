use super::Statement;
use crate::ast::symbols::{StatementContext, StatementView};
use crate::ast::{config::Config, linear::build, symbols::Resolution};
use mlc_expression::Input;
use mlc_syntax::operators::Operator;
use mlc_syntax::parser::out::Span;

impl super::StatementBuilder {
    pub fn create_assignment(
        config: &mut Config,
        target: Input<'_>,
        value: Input<'_>,
        symbols: &mut dyn Resolution,
        context: Option<&dyn StatementView>,
        span: Span,
        compound: Option<Operator>,
    ) -> Statement {
        let Some(op) = compound else {
            return Self::assign_place(config, target, value, symbols, context, span, None);
        };
        // A literal cannot mutate the named slot during evaluation. Keep
        // updates such as i += 1 visible to loop induction analysis.
        if target.0.path().is_some() && value.0.is_literal() {
            return Self::assign_place(config, target, value, symbols, context, span, Some(op));
        }
        // Resolve the compound target once. Its borrow ends with this statement.
        let mut child = StatementContext::fork_from(context);
        child.push_frame();
        let (binding, target) =
            match super::compound::lower(config, target, symbols, &mut child, span) {
                Ok(binding) => binding,
                Err(error) => return Statement::LoweringError(error),
            };
        let assignment =
            Self::assign_place(config, target, value, symbols, Some(&child), span, Some(op));
        let statements = if config.statement_locations() {
            vec![
                Statement::SourcePosition(span),
                binding,
                Statement::SourcePosition(span),
                assignment,
            ]
        } else {
            vec![binding, assignment]
        };
        Statement::AnonymousBlock(super::AnonymousBlock { statements })
    }

    fn assign_place(
        config: &mut Config,
        target: Input<'_>,
        value: Input<'_>,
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
