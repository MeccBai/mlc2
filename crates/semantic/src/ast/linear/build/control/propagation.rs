use super::*;
use crate::ast::statement::StatementBuilder;
use crate::ast::{
    statement::{AnonymousBlock, BranchRecipe, MatchStatement, ReturnStatement, VariantMatch},
    types::{CompileType, UnionType},
};

// Keep the entire split inside the operand, including the early return. The
// existing match lowering owns evaluation order, moves and branch cleanup.
pub(in crate::ast::linear::build) fn conditional_return(
    config: &mut Config,
    expr: Spanned<TempExpr>,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<ResolvedOperand, EirError> {
    let expected = StatementBuilder::enclosing_return_type(
        context.map(|cx| cx as &dyn crate::ast::symbols::FlowContext),
        symbols,
    )
    .flatten()
    .filter(|ty| !ty.is_empty())
    .ok_or_else(|| {
        fail(
            config,
            span,
            "`?` requires an enclosing function with a return value",
        )
    })?;
    let value = resolve(config, expr, symbols, context)?;
    let required = "`?` requires a union or enum declared with `= Success ? Failure`";
    if value.ty.is_empty() {
        return Err(fail(config, span, required));
    }
    let owner = value.ty.unqualified_index(symbols);
    let variable = |v: &Arc<Binding>| {
        ResolvedOperand::value(
            OperandSource::Result {
                value: ExprResult::Variable {
                    id: v.as_ref().into(),
                    span,
                },
                span,
            },
            v.var_type,
        )
    };
    let initialize = |result: &Arc<Binding>, input, recipe| {
        Statement::Initialize(result.clone(), input, BranchRecipe(recipe))
    };
    let exit = |input| Statement::ReturnBlock(ReturnStatement { value: Some(input) });
    let (result, body) = match symbols.get_type(owner) {
        CompileType::Unit(unit) => {
            let Some([ok, err]) = unit
                .variant
                .as_ref()
                .filter(|v| v.propagate)
                .map(|v| v.candidates.as_slice())
            else {
                return Err(fail(config, span, required));
            };
            let target = expected.unqualified_index(symbols);
            let Some([_, failure]) = (match symbols.get_type(target) {
                CompileType::Unit(u) => u
                    .variant
                    .as_ref()
                    .filter(|v| v.propagate)
                    .map(|v| v.candidates.as_slice()),
                _ => None,
            }) else {
                return Err(fail(
                    config,
                    span,
                    "`?` requires a propagation union as the return type",
                ));
            };
            if err.is_immutable(symbols) != failure.is_immutable(symbols)
                || !err.type_check(false, failure, symbols)
                || !failure.type_check(false, err, symbols)
            {
                return Err(fail(
                    config,
                    span,
                    &format!(
                        "Failure type `{}` must exactly match `{}`",
                        err.format(symbols),
                        failure.format(symbols)
                    ),
                ));
            }
            let result = new_binding(config, *ok, span);
            let left = new_binding(config, *ok, span);
            let right = new_binding(config, *err, span);
            let (success, recipe) = prepare_binding(config, variable(&left), *ok, span, symbols)?;
            let (payload, _) = prepare(config, variable(&right), *failure, span, symbols)?;
            let mut wrapped = ResolvedOperand::value(
                OperandSource::Union {
                    owner: target,
                    tag: UnionType::tag_for_index(1),
                    payload: Box::new(payload),
                    span,
                },
                target,
            );
            wrapped.initializer = true;
            let (failure, _) = prepare(config, wrapped, expected, span, symbols)?;
            let (input, _) = prepare(config, value, owner, span, symbols)?;
            let body = Statement::VariantMatch(VariantMatch {
                owned: true,
                value: input,
                owner,
                default: None,
                branches: vec![
                    (0, left, vec![initialize(&result, success, recipe)]),
                    (1, right, vec![exit(failure)]),
                ],
            });
            (result, body)
        }
        CompileType::Enum(e) if e.propagate => {
            if expected.unqualified_index(symbols) != owner {
                return Err(fail(
                    config,
                    span,
                    "`?` requires the same enum as the return type",
                ));
            }
            let [ok, _] = e.values.as_slice() else {
                return Err(fail(
                    config,
                    span,
                    "Propagation requires two resolved enum values",
                ));
            };
            let temp = new_binding(config, owner, span);
            let result = new_binding(config, owner, span);
            let (init, _) = prepare_binding(config, value, owner, span, symbols)?;
            let (success, recipe) = prepare_binding(config, variable(&temp), owner, span, symbols)?;
            let (failure, _) = prepare(config, variable(&temp), expected, span, symbols)?;
            let pattern = match ok.clone() {
                ConstantData::Scalar(mut literal) => {
                    literal.ty = owner;
                    ExprResult::Const { literal, span }
                }
                value => ExprResult::ConstantData { value, span },
            };
            let pattern = MatchPattern::Value(OperandInput {
                source: OperandSource::Result {
                    value: pattern,
                    span,
                },
                target: None,
                transfer: None,
            });
            let branch = Statement::MatchBlock(MatchStatement {
                selector: BranchRecipe(None),
                value: variable(&temp).into_input(span)?,
                branches: vec![
                    (pattern, vec![initialize(&result, success, recipe)]),
                    (MatchPattern::Default, vec![exit(failure)]),
                ],
            });
            (
                result,
                Statement::AnonymousBlock(AnonymousBlock {
                    statements: vec![Statement::VariableDecl(temp, init), branch],
                }),
            )
        }
        _ => return Err(fail(config, span, required)),
    };
    Ok(ResolvedOperand::value(
        OperandSource::Control {
            binding: result.as_ref().into(),
            body: Box::new(body),
            span,
        },
        result.var_type,
    ))
}
