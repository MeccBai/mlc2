use super::{IfStatement, MatchPattern, MatchStatement, Statement, WhileStatement};
use crate::ast::symbols::{StatementScope, StatementView};
use crate::ast::{
    self, TypeIndex,
    config::Config,
    linear::{ConstantData, ExprResult, OperandInput, OperandSource},
    symbols::{self, Resolution, StatementContext},
    types::{self, CompileType},
};
use mlc_diagnostic::error::{CompileError, IllegalUseError};
use mlc_syntax::parser::out::{Span, Spanned, TempExpr, TempMatchPattern, TempScope};

pub(super) fn child_context(
    context: Option<&dyn StatementView>,
    kind: symbols::SupperScopeType,
) -> StatementContext {
    let mut child = StatementContext::fork_from(context);
    child.push_scope(kind);
    child
}

fn same_type(
    config: &mut Config,
    expected: TypeIndex,
    found: TypeIndex,
    symbols: &mut dyn Resolution,
    span: Span,
) -> bool {
    let expected = expected.with_immutability(false, symbols);
    let found = found.with_immutability(false, symbols);
    // Qualifier conversion can intern an imported type in the current arena.
    // Equal checked types need not have the same arena/index identity.
    if !expected.is_empty()
        && !found.is_empty()
        && (expected == found || symbols.get_type(expected) == symbols.get_type(found))
    {
        return true;
    }
    let format = |ty: TypeIndex| {
        if ty.is_empty() {
            "void".to_owned()
        } else {
            ty.format(symbols)
        }
    };
    config.submit_error(
        CompileError::IllegalUse(IllegalUseError::TypeMismatched {
            expected: format(expected),
            found: format(found),
        }),
        span,
    );
    false
}

impl super::StatementBuilder {
    pub(super) fn create_if(
        config: &mut Config,
        prototype: Spanned<TempExpr>,
        then_scope: TempScope,
        else_scope: Option<TempScope>,
        symbols: &mut dyn Resolution,
        context: Option<&dyn StatementView>,
    ) -> Statement {
        let (condition, selector) =
            match crate::ast::linear::build::condition(config, prototype, symbols, context) {
                Ok(input) => input,
                Err(error) => return Statement::LoweringError(error),
            };
        let then_branch = Self::parse_scope(
            config,
            then_scope,
            symbols,
            &mut child_context(context, crate::ast::symbols::SupperScopeType::If),
        );
        if config.is_poisoned() {
            return Statement::Poison;
        }
        let else_branch = else_scope.map(|scope| {
            Self::parse_scope(
                config,
                scope,
                symbols,
                &mut child_context(context, crate::ast::symbols::SupperScopeType::If),
            )
        });
        Statement::IfBlock(IfStatement {
            condition,
            selector,
            then_branch,
            else_branch,
        })
    }

    pub(super) fn create_while(
        config: &mut Config,
        prototype: Spanned<TempExpr>,
        scope: TempScope,
        symbols: &mut dyn Resolution,
        context: Option<&dyn StatementView>,
    ) -> Statement {
        let (condition, selector) =
            match crate::ast::linear::build::condition(config, prototype, symbols, context) {
                Ok(input) => input,
                Err(error) => return Statement::LoweringError(error),
            };
        drop(selector);
        let stmts = Self::parse_scope(
            config,
            scope,
            symbols,
            &mut child_context(context, crate::ast::symbols::SupperScopeType::While),
        );
        Statement::WhileBlock(WhileStatement {
            boolean: symbols.get_base(crate::ast::types::base_type::DataType::Boolean, 1, false),
            condition,
            stmts,
        })
    }

    pub(super) fn create_match(
        config: &mut Config,
        prototype: Spanned<TempExpr>,
        branches: Vec<(TempMatchPattern, TempScope)>,
        symbols: &mut dyn Resolution,
        context: Option<&dyn StatementView>,
    ) -> Statement {
        let span = prototype.1;
        let value = match crate::ast::linear::build::resolve(config, prototype, symbols, context) {
            Ok(value) => value,
            Err(error) => return Statement::LoweringError(error),
        };
        let ty = value.ty;
        if ty.is_empty() {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::CannotInferType),
                span,
            );
            return Statement::Poison;
        }
        if matches!(symbols.get_type(ty).unqualified(symbols), CompileType::Base(base)
            if base.data_type() == types::base_type::DataType::Boolean)
        {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::BooleanMatch),
                span,
            );
            return Statement::Poison;
        }
        let mut default_seen = false;
        if matches!(symbols.get_type(ty).unqualified(symbols), types::CompileType::Unit(unit) if unit.variant.is_some())
        {
            config.submit_error(CompileError::IllegalUse(IllegalUseError::InvalidUnion { reason: "Union match requires a binding and a reference: match (y = reference); by-value match is not supported".into() }), span);
            return Statement::Poison;
        }
        if matches!(
            symbols.get_type(ty).unqualified(symbols),
            types::CompileType::Function(_)
        ) {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::InvalidFunctionPointerOperation),
                span,
            );
            return Statement::Poison;
        }
        let mut parsed = Vec::new();
        for (pattern, scope) in branches {
            let pattern = match pattern {
                TempMatchPattern::Default => {
                    if default_seen {
                        config.submit_error(
                            CompileError::IllegalUse(IllegalUseError::DuplicateDefaultBranch),
                            span,
                        );
                        return Statement::Poison;
                    }
                    default_seen = true;
                    None
                }
                TempMatchPattern::Expression(prototype) => {
                    let span = prototype.1;
                    let pattern =
                        match ast::linear::build::resolve(config, prototype, symbols, context) {
                            Ok(pattern) => pattern,
                            Err(error) => return Statement::LoweringError(error),
                        };
                    if !same_type(config, ty, pattern.ty, symbols, span) {
                        return Statement::Poison;
                    }
                    let Some(pattern) = pattern.into_constant(config, symbols) else {
                        config.submit_error(
                            CompileError::IllegalUse(IllegalUseError::NonConstantMatchCase),
                            span,
                        );
                        return Statement::Poison;
                    };
                    Some((pattern, span))
                }
            };
            let body = Self::parse_scope(
                config,
                scope,
                symbols,
                &mut child_context(context, crate::ast::symbols::SupperScopeType::Match),
            );
            if config.is_poisoned() {
                return Statement::Poison;
            }
            parsed.push((pattern, body));
        }
        if !default_seen {
            let error = match symbols.get_type(ty).unqualified(symbols) {
                CompileType::Enum(enumeration) => {
                    let missing = enumeration
                        .variants
                        .iter()
                        .zip(&enumeration.values)
                        .filter(|(_, value)| {
                            !parsed.iter().any(|(pattern, _)| {
                                pattern
                                    .as_ref()
                                    .is_some_and(|(pattern, _)| pattern.matches_pattern(value))
                            })
                        })
                        .map(|(name, _)| name.as_str())
                        .collect::<Vec<_>>();
                    (!missing.is_empty()).then(|| IllegalUseError::NonExhaustiveEnumMatch {
                        missing: missing.join(", "),
                    })
                }
                _ => Some(IllegalUseError::MissingDefaultBranch),
            };
            if let Some(error) = error {
                config.submit_error(CompileError::IllegalUse(error), span);
                return Statement::Poison;
            }
        }
        let selector = super::BranchRecipe(value.constant.clone());
        let value = match value.into_input(span) {
            Ok(input) => input,
            Err(error) => return Statement::LoweringError(error),
        };
        let mut branches = Vec::with_capacity(parsed.len());
        for (pattern, body) in parsed {
            let pattern = match pattern {
                Some((pattern, span)) => {
                    let value = match pattern {
                        ConstantData::Scalar(mut literal) => {
                            literal.ty = ty;
                            ExprResult::Const { literal, span }
                        }
                        value => ExprResult::ConstantData { value, span },
                    };
                    MatchPattern::Value(OperandInput {
                        source: OperandSource::Result { value, span },
                        target: None,
                        transfer: None,
                    })
                }
                None => MatchPattern::Default,
            };
            branches.push((pattern, body));
        }
        Statement::MatchBlock(MatchStatement {
            selector,
            value,
            branches,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::child_context;
    use crate::ast::symbols::{FlowContext, SupperScopeType as Scope};

    #[test]
    fn branch_inherits_nearest_loop_without_leaking_it_to_siblings() {
        let outer = child_context(None, Scope::While);
        let branch = child_context(Some(&outer), Scope::If);
        let inner = child_context(Some(&branch), Scope::For);
        let arm = child_context(Some(&inner), Scope::Match);
        let sibling = child_context(Some(&outer), Scope::Anonymous);
        assert_eq!(arm.loop_scope().unwrap().1, Scope::For);
        assert_eq!(branch.loop_scope().unwrap().1, Scope::While);
        assert_eq!(sibling.loop_scope(), outer.loop_scope());
        assert!(child_context(None, Scope::If).loop_scope().is_none());
    }
}
