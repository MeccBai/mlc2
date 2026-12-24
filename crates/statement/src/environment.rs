use super::StatementBuilder;
use super::{AnonymousBlock, Binding, Statement};
use crate::ast::ops::*;
use crate::ast::symbols::StatementView;
use crate::ast::{
    config::Config,
    linear::build,
    symbols::{Resolution, StatementContext},
};
use mlc_diagnostic::error::{CompileError, IllegalUseError};
use mlc_syntax::parser::out::{Span, Spanned};
use std::sync::Arc;

pub fn build<'a, B: super::StatementBody>(
    config: &mut Config,
    bindings: impl IntoIterator<Item = (Spanned<String>, mlc_expression::Input<'a>)>,
    scope: B,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
    span: Span,
) -> Statement {
    let mut child = StatementContext::fork_from(context);
    if !child.enter_environment() {
        config.submit_error(
            CompileError::IllegalUse(IllegalUseError::NestedEnvironment),
            span,
        );
        return Statement::Poison;
    }

    child.push_frame();
    let mut statements = Vec::new();
    for ((name, name_span), value) in bindings {
        let at = value.1;
        let result = match build::resolve(config, value, symbols, context) {
            Ok(result) => result,
            Err(error) => return Statement::LoweringError(error),
        };
        if result.ty.is_empty() || result.ty.has_res(symbols) {
            let error = if result.ty.is_empty() {
                IllegalUseError::CannotInferType
            } else {
                IllegalUseError::EnvironmentOwnsResource
            };
            config.submit_error(CompileError::IllegalUse(error), at);
            return Statement::Poison;
        }
        let binding = Arc::new(Binding {
            name: format!("$env_{name}"),
            var_type: result.ty.with_immutability(true, symbols),
            declaration_span: name_span,
            usage: Default::default(),
            constant: Default::default(),
        });
        child.bind_environment(name, binding.clone());
        statements.push(StatementBuilder::declare_operand(
            binding,
            result.into_input(at),
        ));
    }
    statements.extend(scope.lower(config, symbols, &mut child));
    Statement::AnonymousBlock(AnonymousBlock { statements })
}
