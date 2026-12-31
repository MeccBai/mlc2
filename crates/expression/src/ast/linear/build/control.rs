use super::*;
use crate::ast::statement::{Binding, MatchPattern, ResultSlot, Statement};

use std::sync::Arc;

mod propagation;
pub(super) use propagation::conditional_return;

use crate::control::mark_branches;
fn fail(config: &mut Config, span: Span, reason: &str) -> ElirError {
    illegal(
        config,
        IllegalUseError::ControlValue {
            reason: reason.into(),
        },
        span,
    )
}
pub fn initialize<'i>(
    config: &mut Config,
    expr: impl crate::IntoInput<'i>,
    symbols: &mut dyn Resolution,
    context: &dyn StatementView,
) -> Statement {
    let expr = expr.into_input();
    let slot = context.result_slot().unwrap();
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
pub(super) fn new_binding(
    config: &mut dyn crate::ast::config::ResultSlots,
    ty: TypeIndex,
    span: Span,
) -> Arc<Binding> {
    fresh_binding(config, ty, span, "$result.")
}

pub(super) fn fresh_binding(
    config: &mut dyn crate::ast::config::ResultSlots,
    ty: TypeIndex,
    span: Span,
    prefix: &str,
) -> Arc<Binding> {
    let slot = config.next_result();
    Arc::new(Binding {
        constant: Default::default(),
        usage: 1.into(),
        var_type: ty,
        declaration_span: span,
        name: format!("{prefix}{slot}"),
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
    stmt: crate::Control<'_>,
    span: Span,
    expected: Option<TypeIndex>,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<ResolvedOperand, ElirError> {
    let mut child = StatementContext::fork_from(context);
    let slot = Arc::new(ResultSlot {
        expected,
        span,
        binding: Default::default(),
    });
    child.set_result_slot(slot.clone());
    let lowering = config.lowering();
    let body = match stmt {
        crate::Control::Syntax(mut stmt) => {
            mark_branches(&mut stmt);
            lowering.build_statement(config, (stmt, span), symbols, &mut child)
        }
        crate::Control::Bound(i, b) => (b.lower)(&b, i, span, config, symbols, &mut child),
    };
    if config.is_poisoned() {
        return Err(ElirError { span });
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
    lowering.warn_unused(std::slice::from_ref(&body), config);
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
