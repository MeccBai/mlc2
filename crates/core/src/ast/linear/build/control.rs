use super::*;
use crate::ast::statement::{Binding, MatchPattern, ResultSlot, Statement};
use crate::parser::out::{TempScope, TempStmt};
use std::sync::Arc;

/// Lower `expr?` to one consuming method call and two mutually exclusive
/// transfers from its tuple. Keep it inside the operand for short-circuiting.
pub(super) fn conditional_return(
    config: &mut Config,
    expr: Spanned<TempExpr>,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    use crate::ast::{
        statement::{AnonymousBlock, BranchRecipe, IfStatement, ReturnStatement},
        symbols::resolver::{associated_candidate, interface_accessible},
        types::{CompileType, base_type::DataType},
    };
    let Some(expected) = Statement::enclosing_return_type(context, symbols) else {
        return Err(illegal(
            config,
            IllegalUseError::ReturnOutsideFunction,
            span,
        ));
    };
    let Some(expected) = expected.filter(|t| !t.is_empty()) else {
        return Err(fail(
            config,
            span,
            "`?` requires a function that returns a value",
        ));
    };
    let base_span = expr.1;
    let base = resolve(config, expr, symbols, context)?;
    let protocol = "`?` requires an accessible branch(self) -> std::meta::Tuple<bool, T>";
    if base.ty.is_empty() {
        return Err(fail(config, span, protocol));
    }
    let owner = base.ty.unqualified_index(symbols);
    let (index, generic) = associated_candidate(owner, "branch", symbols)
        .ok_or_else(|| fail(config, span, protocol))?;
    let method = symbols.get_interface(index, generic);
    if method.receiver != crate::parser::out::ReceiverKind::Value
        || !method.params.is_empty()
        || !interface_accessible(config, symbols, index, generic, false)
    {
        return Err(fail(config, span, protocol));
    }
    let call = interface::method(
        config,
        base,
        base_span,
        index,
        generic,
        false,
        vec![],
        vec![],
        false,
        span,
        symbols,
        context,
    )?;
    let pair_ty = call.ty;
    let boolean = symbols.get_base(DataType::Boolean, 8, true);
    if pair_ty.is_empty() {
        return Err(fail(config, span, protocol));
    }
    let CompileType::Unit(pair) = symbols.get_type(pair_ty).unqualified(symbols) else {
        return Err(fail(config, span, protocol));
    };
    if !pair.is_tuple() || pair.members.len() != 2 || pair.members[0].member_type != boolean {
        return Err(fail(config, span, protocol));
    }
    let ty = pair.members[1].member_type;
    if ty.is_immutable(symbols) != expected.is_immutable(symbols)
        || !expected.type_check(false, &ty, symbols)
        || !ty.type_check(false, &expected, symbols)
    {
        return Err(fail(
            config,
            span,
            &format!(
                "`?` requires the payload type `{}` to match the return type `{}` exactly",
                ty.format(symbols),
                expected.format(symbols)
            ),
        ));
    }
    let pair = new_binding(config, pair_ty, span);
    let result = new_binding(config, ty, span);
    let field = |field, member_type| {
        ResolvedOperand::value(
            OperandSource::Member {
                base: Box::new(OperandSource::Result {
                    value: ExprResult::Variable {
                        id: pair.as_ref().into(),
                        span,
                    },
                    span,
                }),
                owner: pair_ty,
                member_type,
                through_ref: false,
                writable: true,
                field,
                span,
            },
            member_type,
        )
    };
    let condition = field(0, boolean).into_input(span)?;
    let (yes, recipe) = prepare_binding(config, field(1, ty), ty, span, symbols)?;
    let (no, _) = prepare(config, field(1, ty), expected, span, symbols)?;
    let (init, _) = prepare_binding(config, call, pair_ty, span, symbols)?;
    let body = Statement::AnonymousBlock(AnonymousBlock {
        statements: vec![
            Statement::VariableDecl(pair, init),
            Statement::IfBlock(IfStatement {
                condition,
                selector: BranchRecipe(None),
                then_branch: vec![Statement::Initialize(
                    result.clone(),
                    yes,
                    BranchRecipe(recipe),
                )],
                else_branch: Some(vec![Statement::ReturnBlock(ReturnStatement {
                    value: Some(no),
                })]),
            }),
        ],
    });
    Ok(ResolvedOperand::value(
        OperandSource::Control {
            binding: result.as_ref().into(),
            body: Box::new(body),
            span,
        },
        ty,
    ))
}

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
