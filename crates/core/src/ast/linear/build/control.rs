use super::*;
use crate::ast::statement::{Binding, MatchPattern, ResultSlot, Statement};
use crate::parser::out::{TempScope, TempStmt};
use std::sync::Arc;

mod propagation;
pub(super) use propagation::conditional_return;

// Only the final statement of a value-producing scope contributes a result.
fn mark_tail(scope: &mut TempScope) {
    if let Some((last, _)) = scope.statements.last_mut() {
        if let TempStmt::Tail(e) = last {
            *last = TempStmt::Yield(e.clone());
        } else {
            mark_branches(last);
        }
    }
}
fn mark_branches(stmt: &mut TempStmt) {
    match stmt {
        TempStmt::Anonymous(s) => mark_tail(s),
        TempStmt::If {
            then_scope,
            else_scope,
            ..
        } => {
            mark_tail(then_scope);
            if let Some(s) = else_scope {
                mark_tail(s)
            }
        }
        TempStmt::Match { branches, .. } => {
            for (_, s) in branches {
                mark_tail(s)
            }
        }
        TempStmt::VariantMatch { branches, .. } => {
            for (_, s) in branches {
                mark_tail(s)
            }
        }
        _ => {}
    }
}
fn fail(config: &mut Config, span: Span, reason: &str) -> EirError {
    illegal(
        config,
        IllegalUseError::ControlValue {
            reason: reason.into(),
        },
        span,
    )
}
pub(in crate::ast) fn initialize(
    config: &mut Config,
    expr: Spanned<TempExpr>,
    symbols: &mut dyn Resolution,
    context: &StatementContext,
) -> Statement {
    let slot = context.result_slot.as_ref().unwrap();
    let target = slot.binding.get().map(|b| b.var_type).or(slot.expected);
    let span = expr.1;
    let value = match target {
        Some(ty) => resolve_as(config, expr, ty, symbols, Some(context)),
        None => resolve(config, expr, symbols, Some(context)),
    };
    let value = match value {
        Ok(value) => value,
        Err(e) => return Statement::LoweringError(e),
    };
    if value.ty.is_empty() && target.is_none() {
        return Statement::LoweringError(fail(
            config,
            span,
            "Expected a value at the end of this branch",
        ));
    }
    let ty = target.unwrap_or(value.ty).with_immutability(false, symbols);
    let binding = slot
        .binding
        .get_or_init(|| new_binding(config, ty, slot.span));
    match prepare_binding(config, value, ty, span, symbols) {
        Ok((input, recipe)) => Statement::Initialize(
            binding.clone(),
            input,
            crate::ast::statement::BranchRecipe(recipe),
        ),
        Err(e) => Statement::LoweringError(e),
    }
}
pub(super) fn new_binding(config: &mut Config, ty: TypeIndex, span: Span) -> Arc<Binding> {
    config.result_count += 1;
    Arc::new(Binding {
        constant: Default::default(),
        usage: 1.into(),
        var_type: ty,
        declaration_span: span,
        name: format!("$result.{}", config.result_count),
    })
}

// A right operand with statements must stay behind its short-circuit edge.
pub(super) fn ordered_binary(
    config: &mut Config,
    mut values: Vec<OperandSource>,
    types: Vec<(TypeIndex, Span)>,
    operators: Vec<Operator>,
    ty: TypeIndex,
    span: Span,
) -> OperandSource {
    use crate::ast::statement::{BranchRecipe, IfStatement};
    let Some(last) = values.iter().rposition(OperandSource::has_control) else {
        return OperandSource::Composite {
            operands: values,
            operators,
            span,
        };
    };
    let input = |source| OperandInput {
        source,
        target: None,
        transfer: None,
    };
    if last == 1 && matches!(&operators[..], [Operator::LogicalAnd | Operator::LogicalOr]) {
        let binding = new_binding(config, ty, span);
        let yes = operators[0] == Operator::LogicalOr;
        let shortcut = OperandSource::Result {
            value: ExprResult::Const {
                literal: ConstValue {
                    ty,
                    value: yes.to_string(),
                },
                span,
            },
            span,
        };
        let branch = |v| {
            vec![Statement::Initialize(
                binding.clone(),
                input(v),
                BranchRecipe(None),
            )]
        };
        let rhs = branch(values.pop().unwrap());
        let short = branch(shortcut);
        let (then_branch, otherwise) = if yes { (short, rhs) } else { (rhs, short) };
        let body = Statement::IfBlock(IfStatement {
            selector: BranchRecipe(None),
            condition: input(values.pop().unwrap()),
            then_branch,
            else_branch: Some(otherwise),
        });
        return OperandSource::Control {
            binding: binding.as_ref().into(),
            body: Box::new(body),
            span,
        };
    }
    for (value, (ty, at)) in values.iter_mut().zip(types).take(last) {
        let binding = new_binding(config, ty, at);
        let old = std::mem::replace(
            value,
            OperandSource::WideInt {
                value: 0,
                bits: 1,
                span,
            },
        );
        let body = Statement::Initialize(binding.clone(), input(old), BranchRecipe(None));
        *value = OperandSource::Control {
            binding: binding.as_ref().into(),
            body: Box::new(body),
            span: at,
        };
    }
    OperandSource::Composite {
        operands: values,
        operators,
        span,
    }
}

fn complete(block: &[Statement]) -> bool {
    block.iter().any(|stmt| match stmt {
        Statement::Initialize(..)
        | Statement::Break
        | Statement::Continue
        | Statement::ReturnBlock(_) => true,
        Statement::IfBlock(i) => {
            complete(&i.then_branch) && i.else_branch.as_deref().is_some_and(complete)
        }
        Statement::AnonymousBlock(b) => complete(&b.statements),
        Statement::MatchBlock(m) => m.branches.iter().all(|(_, body)| complete(body)),
        Statement::VariantMatch(m) => {
            m.branches.iter().all(|(_, _, body)| complete(body))
                && m.default.as_deref().is_none_or(complete)
        }
        _ => false,
    })
}

fn pattern_value(input: &OperandInput) -> Option<ConstantData> {
    match &input.source {
        OperandSource::Result {
            value: ExprResult::Const { literal, .. },
            ..
        } => Some(ConstantData::Scalar(literal.clone())),
        OperandSource::Result {
            value: ExprResult::ConstantData { value, .. },
            ..
        } => Some(value.clone()),
        _ => None,
    }
}
fn recipe(body: &[Statement]) -> Option<ConstantValue> {
    let mut stmts = body.iter().filter(|s| {
        !matches!(s, Statement::SourcePosition(_))
            && !matches!(s,Statement::VariableDecl(b,_) if b.is_constant())
    });
    let stmt = stmts.next()?;
    if stmts.next().is_some() {
        return None;
    }
    match stmt {
        Statement::Initialize(_, _, value) => value.0.clone(),
        Statement::AnonymousBlock(b) => recipe(&b.statements),
        Statement::IfBlock(i) => Some(ConstantValue::If(
            Box::new(i.selector.0.clone()?),
            Box::new([recipe(&i.then_branch), recipe(i.else_branch.as_ref()?)]),
        )),
        Statement::MatchBlock(m) => {
            let mut arms = vec![];
            for (pattern, b) in &m.branches {
                let key = match pattern {
                    MatchPattern::Default => None,
                    MatchPattern::Value(p) => Some(pattern_value(p)?),
                };
                arms.push((key, recipe(b)));
            }
            Some(ConstantValue::Match(Box::new(m.selector.0.clone()?), arms))
        }
        _ => None,
    }
}
pub(super) fn resolve_control(
    config: &mut Config,
    mut stmt: TempStmt,
    span: Span,
    expected: Option<TypeIndex>,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    mark_branches(&mut stmt);
    let mut child = context
        .cloned()
        .unwrap_or_else(|| StatementContext::new(EnumBool::False(crate::ast::FuncIndex::empty())));
    let slot = Arc::new(ResultSlot {
        expected,
        span,
        binding: Default::default(),
    });
    child.result_slot = Some(slot.clone());
    let body = Statement::new(config, (stmt, span), symbols, Some(&mut child));
    if config.is_poisoned() {
        return Err(EirError { span });
    }
    if !complete(std::slice::from_ref(&body)) {
        return Err(fail(
            config,
            span,
            "Every branch reaching the end of a value expression must produce a value",
        ));
    }
    let binding = slot
        .binding
        .get()
        .ok_or_else(|| fail(config, span, "No branch produces a value"))?;
    // Expression scopes are stored inside an operand, outside the function statement walk.
    Statement::warn_unused(std::slice::from_ref(&body), config);
    let constant = recipe(std::slice::from_ref(&body));
    let mut result = ResolvedOperand::value(
        OperandSource::Control {
            binding: binding.as_ref().into(),
            body: Box::new(body),
            span,
        },
        binding.var_type,
    );
    result.constant = constant;
    Ok(result)
}
