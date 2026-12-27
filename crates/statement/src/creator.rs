use crate::ast::symbols::{StatementScope, StatementView};
use mlc_syntax::parser;

use super::Statement;
use crate::ast::config::Config;
use crate::ast::linear::{ConstantData, build};
use crate::ast::symbols::{Resolution, StatementContext};
use crate::ast::types;
use mlc_diagnostic::error::{CompileError, IllegalUseError};
use mlc_expression::{Input, syntax};
use mlc_syntax::parser::out::{Span, Spanned, TempMatchPattern, TempStmt};

impl super::StatementBuilder {
    fn reject_check(span: mlc_syntax::lexer::Span) -> Statement {
        use crate::ast::linear::{Intrinsic, OperandInput, OperandSource};
        Statement::Evaluate(OperandInput {
            source: OperandSource::Intrinsic {
                op: Intrinsic::RejectCheck,
                result_type: None,
                span,
                values: vec![OperandInput {
                    source: OperandSource::String {
                        value: String::new(),
                        expected: None,
                        span,
                    },
                    target: None,
                    transfer: None,
                }],
            },
            target: None,
            transfer: None,
        })
    }
    fn check_precondition(
        config: &mut Config,
        value: Spanned<mlc_syntax::parser::out::TempExpr>,
        symbols: &mut dyn Resolution,
        context: &mut dyn StatementScope,
        function: bool,
        handler: Option<parser::Scope>,
        diagnostic: Option<Spanned<mlc_syntax::parser::out::TempExpr>>,
    ) -> Option<Statement> {
        let span = value.1;
        let expression = build::resolve(config, value, symbols, Some(context)).ok()?;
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
            || !matches!(symbols.get_type(ty).unqualified(symbols), types::CompileType::Base(base) if base.data_type() == types::base_type::DataType::Boolean)
        {
            fail(config, "check requires a bool condition");
            return None;
        }
        if function {
            if let Some(block) = handler {
                let mut child = context.fork();
                child.push_frame();
                child.enter_override();
                let mut failure = Self::parse_scope(config, block, symbols, &mut child);
                if !config.ctfe_worker() {
                    return None;
                }
                failure.push(Self::reject_check(span));
                return Some(Statement::IfBlock(super::IfStatement {
                    selector: super::BranchRecipe(None),
                    condition: expression.into_input(span).ok()?,
                    then_branch: vec![],
                    else_branch: Some(failure),
                }));
            }
            if !config.ctfe_worker() {
                return None;
            }
            // A compiler-generated check must not depend on imports or module shadowing.
            use crate::ast::linear::{Intrinsic, OperandInput, OperandSource};
            let input = |source| OperandInput {
                source,
                target: None,
                transfer: None,
            };
            let text = |value| {
                input(OperandSource::String {
                    value,
                    expected: None,
                    span,
                })
            };
            let failure = input(OperandSource::Intrinsic {
                op: Intrinsic::Panic,
                result_type: None,
                values: vec![
                    text("precondition returned false".into()),
                    text(config.current_file().into()),
                ],
                span,
            });
            return Some(Statement::IfBlock(super::IfStatement {
                selector: super::BranchRecipe(None),
                condition: expression.into_input(span).ok()?,
                then_branch: vec![],
                else_branch: Some(vec![Statement::Evaluate(failure)]),
            }));
        }
        if !expression.has_constant_recipe() {
            fail(config, "check requires a compile-time condition");
            return None;
        }
        let result = expression.into_constant(config, symbols);
        if let Some(ConstantData::Scalar(value)) = result {
            if value.value == "false" || value.value == "0" {
                if let Some(call) = diagnostic {
                    // The host rebuilds the same module. Only the original caller
                    // schedules the diagnostic, never the host compilation itself.
                    if config.ctfe_worker() || config.semantic_index().is_some() {
                        return None;
                    }
                    let mut child = context.fork();
                    child.set_diagnostic_call(call.1);
                    let entry = build::resolve(config, call, symbols, Some(&child)).ok()?;
                    entry.into_constant(config, symbols);
                    if !config.is_poisoned() {
                        fail(config, "");
                    }
                } else {
                    fail(config, "precondition returned false");
                }
            }
        }
        None
    }
    pub fn build(
        config: &mut Config,
        prototype: Spanned<TempStmt>,
        symbols: &mut dyn Resolution,
        context: Option<&mut dyn StatementScope>,
    ) -> Statement {
        if config.is_poisoned() {
            return Statement::Poison;
        }
        let statement = Self::create(config, prototype, symbols, context);
        if config.is_poisoned() {
            Statement::Poison
        } else {
            statement
        }
    }

    pub(crate) fn parse_scope(
        config: &mut Config,
        scope: parser::Scope,
        symbols: &mut dyn Resolution,
        context: &mut dyn StatementScope,
    ) -> Vec<Statement> {
        Self::parse_scope_with_tail(config, scope, symbols, context).0
    }

    pub fn parse_scope_with_tail(
        config: &mut Config,
        scope: parser::Scope,
        symbols: &mut dyn Resolution,
        context: &mut dyn StatementScope,
    ) -> (Vec<Statement>, Option<mlc_syntax::lexer::Span>) {
        if config.is_poisoned() {
            return (Vec::new(), None);
        }
        let previous = scope.origin.map(|origin| {
            let lookup = symbols.select_macro(&origin.definition);
            let site = config.replace_macro_site(Some((origin.caller, origin.span)));
            (lookup, site)
        });
        let mut statements = Vec::new();
        let mut spans = Vec::new();
        let mut failed = false;
        for statement in scope.statements {
            if let TempStmt::Precheck {
                check,
                diagnostic,
                caller,
                function,
            } = statement.0
            {
                let parser::out::TempCheck {
                    binding,
                    value,
                    handler,
                    ..
                } = *check;
                if let Some(mut binding) = binding {
                    if function {
                        // A const-function pre binding may depend on its invocation parameters.
                        binding.value_type = types::ValueType::Final;
                    }
                    let span = binding.name_span;
                    let binding = Self::build(
                        config,
                        (TempStmt::Variable(binding), span),
                        symbols,
                        Some(context),
                    );
                    if config.take_poison() {
                        failed = true;
                        continue;
                    }
                    spans.push(span);
                    statements.push(binding);
                }
                let previous = config.replace_diagnostic_file(caller);
                if let Some(check) = Self::check_precondition(
                    config, value, symbols, context, function, handler, diagnostic,
                ) {
                    spans.push(statement.1);
                    statements.push(check);
                }
                config.replace_diagnostic_file(previous);
                failed |= config.take_poison();
                continue;
            }
            if let TempStmt::MacroAssert(condition) = statement.0 {
                if let Ok(value) = build::resolve(config, condition, symbols, Some(context)) {
                    let ty = value.ty;
                    let reason = match value.into_constant(config, symbols) {
                        Some(ConstantData::Scalar(value))
                            if !ty.is_empty()
                                && matches!(symbols.get_type(ty).unqualified(symbols), types::CompileType::Base(base) if base.data_type() == types::base_type::DataType::Boolean) =>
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
            statements.push(Self::build(config, statement, symbols, Some(context)));
            failed |= config.take_poison();
        }
        if failed {
            config.propagate_poison();
        }
        if let Some((lookup, site)) = previous {
            if let Some(old) = lookup {
                symbols.restore_scope(old);
            }
            config.replace_macro_site(site);
        }
        let tail = spans.last().copied();
        let statements = if config.statement_locations() {
            statements
                .into_iter()
                .zip(spans)
                .flat_map(|(statement, span)| [Statement::SourcePosition(span), statement])
                .collect()
        } else {
            statements
        };
        (statements, tail)
    }

    pub fn create_variable(
        config: &mut Config,
        temp_var: super::variable::Variable<'_>,
        symbols: &mut dyn Resolution,
        context: Option<&mut dyn StatementScope>,
    ) -> Statement {
        let view = context.as_deref().map(|c| c as &dyn StatementView);
        let span = temp_var.name_span;
        let name = temp_var.name.clone();
        let Some(declaration) = super::variable::declare(config, temp_var, symbols, view) else {
            if let Some(context) = context {
                context.remember_failed_binding(name, span);
            }
            return Statement::Poison;
        };
        if let Some(context) = context {
            if !context.declare(config, declaration.binding.clone(), span) {
                return Statement::Poison;
            }
        }
        Self::declare_operand(declaration.binding, declaration.initializer)
    }

    pub fn create_loop_exit(
        config: &mut Config,
        is_break: bool,
        context: Option<&dyn StatementView>,
        span: Span,
    ) -> Statement {
        if context.and_then(|c| c.loop_scope()).is_none() {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::LoopControlOutsideLoop),
                span,
            );
            Statement::Poison
        } else if is_break {
            Statement::Break
        } else {
            Statement::Continue
        }
    }

    pub fn create_yield(
        config: &mut Config,
        expr: Input<'_>,
        symbols: &mut dyn Resolution,
        context: Option<&dyn StatementView>,
    ) -> Statement {
        build::control::initialize(config, expr, symbols, context.unwrap())
    }

    fn create(
        config: &mut Config,
        prototype: Spanned<TempStmt>,
        symbols: &mut dyn Resolution,
        context: Option<&mut dyn StatementScope>,
    ) -> Statement {
        let (stmt, span) = prototype;
        let view = context.as_deref().map(|c| c as &dyn StatementView);

        match stmt {
            TempStmt::MacroPanic(reason) => {
                config.submit_error(
                    CompileError::IllegalUse(IllegalUseError::ConstantEvaluation { reason }),
                    span,
                );
                Statement::Poison
            }
            TempStmt::MacroContain {
                left,
                right,
                then_scope,
                else_scope,
            } => {
                let Some(matched) =
                    crate::ast::constraints::contains(config, symbols, &left, &right, span)
                else {
                    return Statement::Poison;
                };
                let selected = if matched { then_scope } else { else_scope };
                Self::build(
                    config,
                    (TempStmt::Anonymous(selected), span),
                    symbols,
                    context,
                )
            }
            TempStmt::MacroSelect {
                value,
                allow_reference,
                cases,
                fallback,
            } => {
                let Some(context) = context else {
                    return Statement::Poison;
                };
                let operand = match build::resolve(config, value, symbols, Some(context)) {
                    Ok(value) => value,
                    Err(e) => return Statement::LoweringError(e),
                };
                operand.shared_read(Some(context));
                let mut selected = fallback;
                for (path, scope) in cases {
                    match crate::ast::constraints::probe(
                        config,
                        symbols,
                        &path,
                        operand.ty,
                        allow_reference,
                        span,
                    ) {
                        Some(true) => {
                            selected = scope;
                            break;
                        }
                        Some(false) => (),
                        None => return Statement::Poison,
                    }
                }
                Self::build(
                    config,
                    (TempStmt::Anonymous(selected), span),
                    symbols,
                    Some(context),
                )
            }
            TempStmt::CompoundAssignment { target, op, value } => Self::create_assignment(
                config,
                syntax(target),
                syntax(value),
                symbols,
                view,
                span,
                Some(op),
            ),
            TempStmt::VariantMatch {
                kind,
                binding,
                value,
                branches,
            } => Self::create_variant_match(
                config,
                kind,
                binding,
                syntax(value),
                branches,
                symbols,
                view,
            ),
            TempStmt::Variable(temp_var) => {
                Self::create_variable(config, temp_var.into(), symbols, context)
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
                Statement::Poison
            }
            TempStmt::Assignment { target, value } => Self::create_assignment(
                config,
                syntax(target),
                syntax(value),
                symbols,
                view,
                span,
                None,
            ),
            TempStmt::Yield(expr) => Self::create_yield(config, syntax(expr), symbols, view),
            TempStmt::Tail(expr) | TempStmt::Expression(expr) => {
                match crate::ast::linear::build::evaluate(config, expr, symbols, view) {
                    Ok(input) => Statement::Evaluate(input),
                    Err(error) => Statement::LoweringError(error),
                }
            }
            TempStmt::Return(expr) if context.as_ref().is_some_and(|c| c.in_override()) => {
                let mut statements = vec![];
                if let Some(value) = expr {
                    statements.push(Self::build(
                        config,
                        (TempStmt::Expression(value), span),
                        symbols,
                        context,
                    ));
                }
                statements.push(Self::reject_check(span));
                Statement::AnonymousBlock(super::AnonymousBlock { statements })
            }
            TempStmt::Return(expr) => {
                Self::create_return(config, expr.map(syntax), symbols, view, span)
            }
            TempStmt::If {
                condition,
                then_scope,
                else_scope,
            } => Self::create_if(config, condition, then_scope, else_scope, symbols, view),
            TempStmt::While { condition, scope } => {
                Self::create_while(config, condition, scope, symbols, view)
            }
            TempStmt::Match { value, branches } => {
                let branches = branches
                    .into_iter()
                    .map(|(pattern, block)| {
                        let value = match pattern {
                            TempMatchPattern::Default => None,
                            TempMatchPattern::Expression(expr) => Some(syntax(expr)),
                        };
                        (value, block)
                    })
                    .collect();
                Self::create_match(config, syntax(value), branches, symbols, view)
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
                syntax(iterator),
                scope,
                symbols,
                view,
            ),
            TempStmt::Environment { bindings, scope } => {
                let bindings = bindings
                    .into_iter()
                    .map(|b| ((b.name, b.name_span), syntax(b.value)));
                super::environment::build(config, bindings, scope, symbols, view, span)
            }
            TempStmt::Anonymous(scope) => {
                let mut child = StatementContext::fork_from(view);
                child.push_frame();
                Statement::AnonymousBlock(super::AnonymousBlock {
                    statements: Self::parse_scope(config, scope, symbols, &mut child),
                })
            }
            TempStmt::Break | TempStmt::Continue => {
                Self::create_loop_exit(config, matches!(stmt, TempStmt::Break), view, span)
            }
        }
    }
}
