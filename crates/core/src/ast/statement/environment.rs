use super::{AnonymousBlock, Binding, Statement};
use crate::ast::{
    FuncIndex,
    config::Config,
    linear::build,
    symbols::{EnumBool, Resolution, StatementContext},
};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::{Span, TempEnvBinding, TempScope};
use std::sync::Arc;

pub(super) fn build(
    config: &mut Config,
    bindings: Vec<TempEnvBinding>,
    scope: TempScope,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
    span: Span,
) -> Statement {
    let mut child = context
        .cloned()
        .unwrap_or_else(|| StatementContext::new(EnumBool::False(FuncIndex::empty())));
    if child.in_environment {
        config.submit_error(
            CompileError::IllegalUse(IllegalUseError::NestedEnvironment),
            span,
        );
        return Statement::Poison;
    }
    child.in_environment = true;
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
            read_count: Default::default(),
            constant: Default::default(),
        });
        child.environment.insert(name, binding.clone());
        statements.push(Statement::declare_operand(binding, result.into_input(at)));
    }
    statements.extend(Statement::parse_scope(config, scope, symbols, &mut child));
    Statement::AnonymousBlock(AnonymousBlock { statements })
}
