use super::{AnonymousBlock, Binding, Statement};
use crate::ast::ops::*;
use crate::ast::statement::StatementBuilder;
use crate::ast::symbols::StatementView;
use crate::ast::{
    config::Config,
    linear::build,
    symbols::{Resolution, StatementContext},
};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::{Span, TempEnvBinding, TempScope};
use std::sync::Arc;

pub(super) fn build(
    config: &mut Config,
    bindings: Vec<TempEnvBinding>,
    scope: TempScope,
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
    for entry in bindings {
        let at = entry.value.1;
        let result = match build::resolve(config, entry.value, symbols, context) {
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
        let name = entry.name;
        let binding = Arc::new(Binding {
            name: format!("$env_{name}"),
            var_type: result.ty.with_immutability(true, symbols),
            declaration_span: entry.name_span,
            usage: Default::default(),
            constant: Default::default(),
        });
        child.bind_environment(name, binding.clone());
        statements.push(StatementBuilder::declare_operand(
            binding,
            result.into_input(at),
        ));
    }
    statements.extend(StatementBuilder::parse_scope(
        config, scope, symbols, &mut child,
    ));
    Statement::AnonymousBlock(AnonymousBlock { statements })
}
