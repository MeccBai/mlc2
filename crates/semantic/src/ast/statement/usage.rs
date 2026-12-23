use super::Statement;
use crate::{ast::config::Warnings, diagnostic::warning::Warning};

impl super::StatementBuilder {
    /// Run after the complete body, so references in nested scopes are counted.
    pub(crate) fn warn_unused(body: &[Statement], config: &mut dyn Warnings) {
        if config.is_poisoned() {
            return;
        }
        for statement in body {
            match statement {
                Statement::VariantMatch(block) => {
                    // Each arm has its own payload type but shares one source binding.
                    if let Some((_, binding, _)) = block.branches.first()
                        && block
                            .branches
                            .iter()
                            .all(|(_, arm, _)| arm.usage.get() == 0)
                    {
                        config.submit_warning(
                            Warning::UnusedVariable {
                                name: binding.name.clone(),
                            },
                            binding.declaration_span,
                        );
                    }
                    for (_, _, body) in &block.branches {
                        Self::warn_unused(body, config);
                    }
                    if let Some(body) = &block.default {
                        Self::warn_unused(body, config);
                    }
                }
                Statement::VariableDecl(variable, _) if variable.usage.get() == 0 => {
                    config.submit_warning(
                        Warning::UnusedVariable {
                            name: variable.name.clone(),
                        },
                        variable.declaration_span,
                    );
                }
                Statement::VariableDecl(variable, initializer) => {
                    if !variable.name.starts_with('$')
                        && variable.usage.only_shared_reads()
                        && matches!(
                            initializer.source,
                            crate::ast::linear::OperandSource::Unary {
                                op: mlc_syntax::operators::Operator::MutOf,
                                ..
                            }
                        )
                    {
                        config.submit_warning(
                            Warning::UnnecessaryMutBorrow {
                                name: variable.name.clone(),
                            },
                            variable.declaration_span,
                        );
                    }
                    if variable.usage.can_be_val() {
                        config.submit_warning(
                            Warning::UnnecessaryVar {
                                name: variable.name.clone(),
                            },
                            variable.declaration_span,
                        );
                    }
                }
                Statement::IfBlock(branch) => {
                    Self::warn_unused(&branch.then_branch, config);
                    if let Some(body) = &branch.else_branch {
                        Self::warn_unused(body, config);
                    }
                }
                Statement::WhileBlock(block) => Self::warn_unused(&block.stmts, config),
                // The counted-loop binding is used by its generated condition/update.
                Statement::ForBlock(block) => Self::warn_unused(&block.stmts, config),
                Statement::MatchBlock(block) => {
                    for (_, body) in &block.branches {
                        Self::warn_unused(body, config);
                    }
                }
                Statement::AnonymousBlock(block) => Self::warn_unused(&block.statements, config),
                _ => {}
            }
        }
    }
}
