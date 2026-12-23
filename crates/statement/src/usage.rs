use super::Statement;
use crate::ast::config::Warnings;
use mlc_diagnostic::warning::Warning;

impl super::StatementBuilder {
    /// Run after the complete body, so references in nested scopes are counted.
    pub fn warn_unused(body: &[Statement], config: &mut dyn Warnings) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AnonymousBlock, Binding, StatementBuilder,
        ast::{
            TypeIndex,
            linear::{OperandInput, OperandSource},
        },
    };
    use mlc_syntax::lexer::Span;
    use std::sync::Arc;

    #[derive(Default)]
    struct Recorder(Vec<(Warning, Span)>);
    impl mlc_diagnostic::Diagnostics for Recorder {
        fn is_poisoned(&self) -> bool {
            false
        }
        fn submit_error(&mut self, error: mlc_diagnostic::error::CompileError, _: Span) {
            panic!("{error:?}");
        }
    }
    impl Warnings for Recorder {
        fn submit_warning(&mut self, warning: Warning, span: Span) {
            self.0.push((warning, span));
        }
    }

    #[test]
    fn nested_declaration_warning_needs_only_diagnostics() {
        let span = (4..9).into();
        let binding = Arc::new(Binding {
            constant: Default::default(),
            usage: Default::default(),
            declaration_span: span,
            name: "local".into(),
            var_type: TypeIndex::empty(),
        });
        let input = OperandInput {
            source: OperandSource::String {
                value: String::new(),
                expected: None,
                span,
            },
            target: None,
            transfer: None,
        };
        let body = [Statement::AnonymousBlock(AnonymousBlock {
            statements: vec![Statement::VariableDecl(binding.clone(), input)],
        })];
        let mut recorder = Recorder::default();
        StatementBuilder::warn_unused(&body, &mut recorder);
        assert_eq!(
            recorder.0,
            vec![(
                Warning::UnusedVariable {
                    name: "local".into()
                },
                span
            )]
        );
        binding.usage.increment();
        recorder.0.clear();
        StatementBuilder::warn_unused(&body, &mut recorder);
        assert!(recorder.0.is_empty());
    }
}
