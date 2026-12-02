use mlc_syntax::parser;

use super::{Statement, Variable};
use crate::ast::arena::FuncIndex;
use crate::ast::config::Config;
use crate::ast::expression::Expression;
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
        let expression = Expression::new(config, value.clone(), symbols, Some(context));
        if expression.is_poisoned() {
            return None;
        }
        let fail = |config: &mut Config, reason: &str| {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::ConstantEvaluation {
                    reason: reason.into(),
                }),
                span,
            )
        };
        let Expression::FuncCallE(call, _) = &expression else {
            fail(config, "pre requires a call to a const func returning bool");
            return None;
        };
        if !matches!(call.func, EnumBool::False(index) if call.callee.is_none() && symbols.get_function_regular(index).constant)
        {
            fail(config, "pre requires a call to a const func returning bool");
            return None;
        }
        let ty = expression.type_inference(config, symbols);
        if ty.is_empty()
            || !matches!(symbols.get_type(ty).unqualified(), types::CompileType::Base(base) if base.data_type() == types::base_type::DataType::Boolean)
        {
            fail(config, "pre requires a const func returning bool");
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
        if !expression.is_const(symbols) {
            fail(config, "pre arguments must be compile-time constants");
            return None;
        }
        let previous = std::mem::replace(&mut config.evaluating_precondition, true);
        let result = expression.const_fold(config, symbols);
        config.evaluating_precondition = previous;
        if let Expression::ConstValueE(value, _) = result {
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
        if config.is_poisoned() {
            return Vec::new();
        }
        let mut statements = Vec::new();
        let mut spans = Vec::new();
        let mut failed = false;
        for statement in scope.statements {
            if let TempStmt::Precheck { value, function } = statement.0 {
                if let Some(check) =
                    Self::check_precondition(config, value, symbols, context, function)
                {
                    spans.push(statement.1);
                    statements.push(check);
                }
                failed |= config.take_poison();
                continue;
            }
            if let TempStmt::MacroAssert {
                field,
                value,
                requirement,
                expansion,
            } = statement.0
            {
                let expression = Expression::new(config, value, symbols, Some(context));
                if !expression.is_poisoned() {
                    let ty = expression.type_inference(config, symbols);
                    if !ty.is_empty() {
                        let generic = crate::ast::generic::GenericRequire::find(
                            config,
                            &requirement,
                            symbols,
                        );
                        let reason = match generic {
                            Some(index) => index
                                .first_failure(ty, symbols)
                                .map(|(rule, reason)| format!("{rule}: {reason}")),
                            None => Some(format!(
                                "unknown constraint {}",
                                requirement.segments.join("::")
                            )),
                        };
                        if let Some(reason) = reason {
                            config.submit_error(
                                CompileError::IllegalUse(IllegalUseError::MacroConstraint {
                                    field,
                                    ty: ty.format(symbols),
                                    requirement: requirement.segments.join("::"),
                                    reason,
                                    expansion,
                                }),
                                statement.1,
                            );
                        }
                    }
                }
                failed |= config.take_poison();
                continue;
            }
            spans.push(statement.1);
            statements.push(Self::new(config, statement, symbols, Some(context)));
            failed |= config.take_poison();
        }
        if context.frames().len() == 1 {
            let params = match context.belong() {
                EnumBool::False(index) if !index.is_empty() => {
                    symbols.get_function_regular(*index).params.clone()
                }
                EnumBool::True(index) if !index.is_empty() => {
                    symbols.get_interface_regular(*index).params.clone()
                }
                _ => Vec::new(),
            };
            context.resources.parameters(&params, symbols);
            let result = match context.belong() {
                EnumBool::False(index) if !index.is_empty() => {
                    symbols.get_function_regular(*index).ret_type
                }
                EnumBool::True(index) if !index.is_empty() => {
                    symbols.get_interface_regular(*index).ret_type
                }
                _ => None,
            };
            let receiver = match context.belong() {
                EnumBool::True(index) if !index.is_empty() => {
                    symbols.get_interface_regular(*index).receiver_type
                }
                _ => None,
            };
            if !failed {
                super::escape::check(&statements, result, &params, receiver, config, symbols);
                failed |= config.take_poison();
            }
            for (statement, span) in statements.iter().zip(spans.iter().copied()) {
                let before = context.resources.clone();
                context
                    .resources
                    .statement(statement, result, config, symbols, span);
                if config.take_poison() {
                    context.resources = before;
                    failed = true;
                }
            }
        }
        if failed {
            config.propagate_poison();
        }
        if config.statement_locations() {
            statements
                .into_iter()
                .zip(spans)
                .flat_map(|(statement, span)| [Self::SourcePosition(span), statement])
                .collect()
        } else {
            statements
        }
    }

    fn create(
        config: &mut Config,
        prototype: Spanned<TempStmt>,
        symbols: &mut dyn Resolution,
        mut context: Option<&mut StatementContext>,
    ) -> Self {
        let (stmt, span) = prototype;

        match stmt {
            TempStmt::CompoundAssignment { target, op, value } => {
                let lowered = Self::new(
                    config,
                    (super::compound::lower(target, op, value, span), span),
                    symbols,
                    context,
                );
                super::compound::check(lowered, config, symbols, span)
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
                let variable = Variable::new(config, temp_var, symbols, context.as_deref_mut());
                if variable.is_poisoned() {
                    if let Some(context) = context {
                        context.remember_failed_binding(name, span);
                    }
                    return Self::Poison;
                }
                if let Some(context) = context {
                    if !context.declare(config, variable.clone(), span) {
                        return Self::Poison;
                    }
                }
                Statement::VariableDecl(variable)
            }
            TempStmt::MacroFor { .. }
            | TempStmt::MacroAssert { .. }
            | TempStmt::Precheck { .. } => {
                config.submit_error(
                    CompileError::IllegalUse(IllegalUseError::MacroExpansionRequired),
                    span,
                );
                Self::Poison
            }
            TempStmt::Assignment { target, value } => {
                let ctxt = context.map(|ctxt| &*ctxt);
                let right_expr = Expression::new(config, value, symbols, ctxt);
                if right_expr.is_poisoned() {
                    return Self::Poison;
                }
                let left_expr = Expression::new(config, target, symbols, ctxt);
                if left_expr.is_poisoned() {
                    return Self::Poison;
                }
                if left_expr.assignable(config, symbols) == false {
                    config.submit_error(
                        CompileError::IllegalUse(IllegalUseError::InvalidAssignment),
                        span,
                    );
                    return Self::Poison;
                }
                let target_type = left_expr.type_inference(config, symbols);
                let source_type = right_expr.type_inference(config, symbols);
                let checked_type = [target_type, source_type].iter().any(|ty| {
                    !ty.is_empty()
                        && matches!(
                            symbols.get_type(*ty).unqualified(),
                            types::CompileType::Function(_) | types::CompileType::Str
                        )
                });
                right_expr.check_constant_range(target_type, config, symbols, span);
                if config.is_poisoned() {
                    return Self::Poison;
                }
                let compatible = right_expr
                    .numeric_initialization(target_type, config, symbols)
                    .unwrap_or_else(|| {
                        !checked_type || right_expr.type_check(&target_type, config, symbols)
                    });
                if !compatible {
                    config.submit_error(
                        CompileError::IllegalUse(IllegalUseError::TypeMismatched {
                            expected: target_type.format(symbols),
                            found: source_type.format(symbols),
                        }),
                        span,
                    );
                    return Self::Poison;
                }
                Self::Assignment(super::Assignment {
                    variable: Box::new(left_expr),
                    value: Box::new(right_expr.normalize_initializer(target_type, symbols)),
                })
            }
            TempStmt::Expression(expr) => {
                let immut = context.map(|m| &*m);
                Self::Expression(Expression::new(config, expr, symbols, immut))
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
