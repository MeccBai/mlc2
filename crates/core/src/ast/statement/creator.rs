use mlc_syntax::parser;

use super::{Binding, Statement};
use crate::ast::arena::FuncIndex;
use crate::ast::config::Config;
use crate::ast::linear::{ConstantData, build};
use crate::ast::statement::ReturnStatement;
use crate::ast::symbols::Resolution;
use crate::ast::symbols::{EnumBool, StatementContext, SymbolTable};
use crate::ast::types;
use crate::diagnostic::error::CompileError;
use crate::diagnostic::error::IllegalUseError;
use crate::parser::out::{Spanned, TempStmt};

impl Statement {
    fn check_precondition(
        config: &mut Config,
        value: Spanned<crate::parser::out::TempExpr>,
        symbols: &mut dyn Resolution,
        context: &mut StatementContext,
        function: bool,
    ) -> Option<Self> {
        let span = value.1;
        let expression = build::resolve(config, value.clone(), symbols, Some(context)).ok()?;
        let fail = |config: &mut Config, reason: &str| {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::ConstantEvaluation {
                    reason: reason.into(),
                }),
                span,
            )
        };
        let ty = expression.ty;
        if ty.is_empty()
            || !matches!(symbols.get_type(ty).unqualified(), types::CompileType::Base(base) if base.data_type() == types::base_type::DataType::Boolean)
        {
            fail(config, "check requires a bool condition");
            return None;
        }
        if function {
            if !config.ctfe_worker {
                return None;
            }
            use crate::parser::out::{TempCallee, TempExpr, TempLiteralKind, TempPath, TempScope};
            let literal = |text: String| {
                (
                    TempExpr::Literal {
                        kind: TempLiteralKind::String,
                        text: serde_json::to_string(&text).expect("string literal"),
                    },
                    span,
                )
            };
            let reason = (
                TempExpr::Call {
                    callee: TempCallee::Expr(Box::new((
                        TempExpr::Path(TempPath {
                            segments: ["std", "builtin", "__panic"].map(str::to_owned).to_vec(),
                        }),
                        span,
                    ))),
                    args: vec![
                        literal("precondition returned false".into()),
                        literal(config.current_file().into()),
                    ],
                },
                span,
            );
            return Some(Self::new(
                config,
                (
                    TempStmt::If {
                        condition: (
                            TempExpr::Unary {
                                op: mlc_syntax::operators::Operator::LogicalNot,
                                value: Box::new(value),
                            },
                            span,
                        ),
                        then_scope: TempScope {
                            statements: vec![(TempStmt::Expression(reason), span)],
                        },
                        else_scope: None,
                    },
                    span,
                ),
                symbols,
                Some(context),
            ));
        }
        if !expression.has_constant_recipe() {
            fail(config, "check requires a compile-time condition");
            return None;
        }
        let previous = std::mem::replace(&mut config.evaluating_precondition, true);
        let result = expression.into_constant(config, symbols);
        config.evaluating_precondition = previous;
        if let Some(ConstantData::Scalar(value)) = result {
            if value.value == "false" || value.value == "0" {
                fail(config, "precondition returned false");
            }
        }
        None
    }
    pub fn new(
        config: &mut Config,
        prototype: Spanned<TempStmt>,
        symbols: &mut dyn Resolution,
        context: Option<&mut StatementContext>,
    ) -> Self {
        if config.is_poisoned() {
            return Self::Poison;
        }
        let statement = Self::create(config, prototype, symbols, context);
        if config.is_poisoned() {
            Self::Poison
        } else {
            statement
        }
    }

    pub(crate) fn parse_scope(
        config: &mut Config,
        scope: parser::Scope,
        symbols: &mut dyn Resolution,
        context: &mut StatementContext,
    ) -> Vec<Self> {
        Self::parse_scope_with_tail(config, scope, symbols, context).0
    }

    pub(in crate::ast) fn parse_scope_with_tail(
        config: &mut Config,
        scope: parser::Scope,
        symbols: &mut dyn Resolution,
        context: &mut StatementContext,
    ) -> (Vec<Self>, Option<crate::lexer::Span>) {
        if config.is_poisoned() {
            return (Vec::new(), None);
        }
        let mut statements = Vec::new();
        let mut spans = Vec::new();
        let mut failed = false;
        for statement in scope.statements {
            if let TempStmt::Precheck {
                mut binding,
                value,
                function,
            } = statement.0
            {
                if function {
                    // A const-function pre binding may depend on its invocation parameters.
                    binding.value_type = types::ValueType::Final;
                }
                let span = binding.name_span;
                let previous = std::mem::replace(&mut config.evaluating_precondition, true);
                let binding = Self::new(
                    config,
                    (TempStmt::Variable(binding), span),
                    symbols,
                    Some(context),
                );
                config.evaluating_precondition = previous;
                if config.take_poison() {
                    failed = true;
                    continue;
                }
                spans.push(span);
                statements.push(binding);
                if let Some(check) =
                    Self::check_precondition(config, value, symbols, context, function)
                {
                    spans.push(statement.1);
                    statements.push(check);
                }
                failed |= config.take_poison();
                continue;
            }
            if let TempStmt::MacroAssert(condition) = statement.0 {
                if let Ok(value) = build::resolve(config, condition, symbols, Some(context)) {
                    let ty = value.ty;
                    let reason = match value.into_constant(config, symbols) {
                        Some(ConstantData::Scalar(value))
                            if !ty.is_empty()
                                && matches!(symbols.get_type(ty).unqualified(), types::CompileType::Base(base) if base.data_type() == types::base_type::DataType::Boolean) =>
                        {
                            if value.value == "true" || value.value == "1" {
                                None
                            } else {
                                Some("std::meta::assert failed")
                            }
                        }
                        _ => Some("std::meta::assert requires a compile-time bool"),
                    };
                    if let Some(reason) = reason {
                        config.submit_error(
                            CompileError::IllegalUse(IllegalUseError::ConstantEvaluation {
                                reason: reason.into(),
                            }),
                            statement.1,
                        );
                    }
                }
                failed |= config.take_poison();
                continue;
            }
            spans.push(statement.1);
            statements.push(Self::new(config, statement, symbols, Some(context)));
            failed |= config.take_poison();
        }
        if failed {
            config.propagate_poison();
        }
        let tail = spans.last().copied();
        let statements = if config.statement_locations() {
            statements
                .into_iter()
                .zip(spans)
                .flat_map(|(statement, span)| [Self::SourcePosition(span), statement])
                .collect()
        } else {
            statements
        };
        (statements, tail)
    }

    fn create(
        config: &mut Config,
        prototype: Spanned<TempStmt>,
        symbols: &mut dyn Resolution,
        mut context: Option<&mut StatementContext>,
    ) -> Self {
        let (stmt, span) = prototype;

        match stmt {
            TempStmt::MacroPanic(reason) => {
                config.submit_error(
                    CompileError::IllegalUse(IllegalUseError::ConstantEvaluation { reason }),
                    span,
                );
                Self::Poison
            }
            TempStmt::MacroContain {
                left,
                right,
                then_scope,
                else_scope,
            } => {
                let find = |path: &crate::parser::out::TempPath| {
                    crate::ast::generic::GenericRequire::find(config, path, symbols)
                };
                let (Some(left), Some(right)) = (find(&left), find(&right)) else {
                    config.submit_error(
                        CompileError::IllegalUse(IllegalUseError::ConstantEvaluation {
                            reason: "std::meta::contain expects two declared generic constraints"
                                .into(),
                        }),
                        span,
                    );
                    return Self::Poison;
                };
                let scope = if symbols
                    .get_generic(left)
                    .contains(symbols.get_generic(right), symbols)
                {
                    then_scope
                } else {
                    else_scope
                };
                Self::new(config, (TempStmt::Anonymous(scope), span), symbols, context)
            }
            TempStmt::MacroSelect {
                allow_reference,
                value,
                cases,
                fallback,
            } => {
                let Some(context) = context else {
                    return Self::Poison;
                };
                let value = match build::resolve(config, value, symbols, Some(context)) {
                    Ok(value) => value,
                    Err(error) => return Self::LoweringError(error),
                };
                let ty = value.ty;
                if ty.is_empty() {
                    return Self::Poison;
                }
                let mut selected = fallback;
                for (requirement, scope) in cases {
                    let Some(index) =
                        crate::ast::generic::GenericRequire::find(config, &requirement, symbols)
                    else {
                        config.submit_error(
                            CompileError::IllegalUse(IllegalUseError::ConstantEvaluation {
                                reason: format!(
                                    "Unknown generic constraint {}",
                                    requirement.segments.join("::")
                                ),
                            }),
                            span,
                        );
                        return Self::Poison;
                    };
                    if index.matches_with_reference(ty, symbols, allow_reference) {
                        selected = scope;
                        break;
                    }
                }
                Self::new(
                    config,
                    (TempStmt::Anonymous(selected), span),
                    symbols,
                    Some(context),
                )
            }
            TempStmt::CompoundAssignment { target, op, value } => {
                let mut child = context
                    .as_deref()
                    .cloned()
                    .unwrap_or_else(|| StatementContext::new(EnumBool::False(FuncIndex::empty())));
                child.push_frame();
                let (binding, target) =
                    match super::compound::lower(config, target, symbols, &mut child, span) {
                        Ok(binding) => binding,
                        Err(error) => return Self::LoweringError(error),
                    };
                let assignment = Self::create_assignment(
                    config,
                    target,
                    value,
                    symbols,
                    Some(&child),
                    span,
                    Some(op),
                );
                let statements = if config.statement_locations() {
                    vec![
                        Self::SourcePosition(span),
                        binding,
                        Self::SourcePosition(span),
                        assignment,
                    ]
                } else {
                    vec![binding, assignment]
                };
                Self::AnonymousBlock(super::AnonymousBlock { statements })
            }
            TempStmt::VariantMatch {
                binding,
                value,
                branches,
            } => Self::create_variant_match(
                config,
                binding,
                value,
                branches,
                symbols,
                context.as_deref(),
            ),
            TempStmt::Variable(temp_var) => {
                let span = temp_var.name_span;
                let name = temp_var.name.clone();
                let Some(declaration) =
                    Binding::declare(config, temp_var, symbols, context.as_deref_mut())
                else {
                    if let Some(context) = context {
                        context.remember_failed_binding(name, span);
                    }
                    return Self::Poison;
                };
                if let Some(context) = context {
                    if !context.declare(config, declaration.binding.clone(), span) {
                        return Self::Poison;
                    }
                }
                Self::declare_operand(declaration.binding, declaration.initializer)
            }
            TempStmt::MacroFor { .. }
            | TempStmt::MacroAssert(_)
            | TempStmt::Precheck { .. }
            | TempStmt::StaticIf { .. }
            | TempStmt::StaticMatch { .. } => {
                config.submit_error(
                    CompileError::IllegalUse(IllegalUseError::MacroExpansionRequired),
                    span,
                );
                Self::Poison
            }
            TempStmt::Assignment { target, value } => Self::create_assignment(
                config,
                target,
                value,
                symbols,
                context.as_deref(),
                span,
                None,
            ),
            TempStmt::Expression(expr) => {
                let immut = context.map(|m| &*m);
                match crate::ast::linear::build::evaluate(config, expr, symbols, immut) {
                    Ok(input) => Self::Evaluate(input),
                    Err(error) => Self::LoweringError(error),
                }
            }
            TempStmt::Return(expr) => {
                Self::create_return(config, expr, symbols, context.as_deref(), span)
            }
            TempStmt::If {
                condition,
                then_scope,
                else_scope,
            } => Self::create_if(
                config,
                condition,
                then_scope,
                else_scope,
                symbols,
                context.as_deref(),
            ),
            TempStmt::While { condition, scope } => {
                Self::create_while(config, condition, scope, symbols, context.as_deref())
            }
            TempStmt::Match { value, branches } => {
                Self::create_match(config, value, branches, symbols, context.as_deref())
            }
            TempStmt::For {
                binding,
                mode,
                iterator,
                scope,
            } => Self::create_for(
                config,
                binding,
                mode,
                iterator,
                scope,
                symbols,
                context.as_deref(),
            ),
            TempStmt::Environment { bindings, scope } => super::environment::build(
                config,
                bindings,
                scope,
                symbols,
                context.as_deref(),
                span,
            ),
            TempStmt::Anonymous(scope) => {
                let mut child = context
                    .as_deref()
                    .cloned()
                    .unwrap_or_else(|| StatementContext::new(EnumBool::False(FuncIndex::empty())));
                child.push_frame();
                Self::AnonymousBlock(super::AnonymousBlock {
                    statements: Self::parse_scope(config, scope, symbols, &mut child),
                })
            }
            TempStmt::Break | TempStmt::Continue => {
                if context
                    .as_deref()
                    .and_then(|context| context.loop_scope())
                    .is_none()
                {
                    config.submit_error(
                        CompileError::IllegalUse(IllegalUseError::LoopControlOutsideLoop),
                        span,
                    );
                    Self::Poison
                } else if matches!(stmt, TempStmt::Break) {
                    Self::Break
                } else {
                    Self::Continue
                }
            }
        }
    }
}
