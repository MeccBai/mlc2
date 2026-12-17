use super::*;
use crate::ast::{
    attribute::{invalid_operator, validate::unit_origin},
    generic::{Constraints, GenericTypeRequire},
    operand::{InfixStep, infix_steps},
    symbols::resolver::{bound_accessible, interface_accessible},
    types::CompileType,
};

pub(super) fn resolve(
    config: &mut Config,
    left: (ResolvedOperand, Span),
    op: &Operator,
    right: (ResolvedOperand, Span),
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    let (left, left_span) = left;
    let (mut right, right_span) = right;
    let Some((file, owner)) = unit_origin(left.ty, symbols) else {
        return reject(
            config,
            span,
            "expected both operands to have the same Unit type",
        );
    };
    let operators = &symbols.table(file).operator_interfaces;
    let (selected, candidates) = if *op == Operator::Index
        && left.is_writable(symbols)
        && let Some(methods) = operators.get(&(owner.to_owned(), Operator::IndexMut))
    {
        (&Operator::IndexMut, Some(methods))
    } else {
        (op, operators.get(&(owner.to_owned(), op.clone())))
    };
    let (index, generic) = match candidates.map(Vec::as_slice) {
        Some(&[candidate]) => candidate,
        None => return reject(config, span, format!("{owner} has no overload for {op:?}")),
        _ => {
            return reject(
                config,
                span,
                "ambiguous index overload; call the desired method explicitly",
            );
        }
    };
    if !interface_accessible(config, symbols, index, generic, false)
        && !bound_accessible(
            context,
            symbols,
            left.ty,
            index,
            generic,
            |requirement| matches!(requirement, Constraints::Type(GenericTypeRequire::Operator(tag)) if tag == selected),
        )
    {
        return Err(illegal(
            config,
            IllegalUseError::MemberAccessViolation,
            span,
        ));
    }
    if *op != Operator::Index
        && (right.ty.is_empty() || !left.ty.type_check(false, &right.ty, symbols))
    {
        return reject(
            config,
            span,
            "expected both operands to have the same Unit type",
        );
    }
    let method = symbols.get_interface(index, generic);
    if method.environment != 0 && !context.is_some_and(|context| context.in_environment) {
        return reject(config, span, "the overload requires an anonymous env scope");
    }
    if matches!(
        symbols.get_type(method.params[0].0).unqualified(symbols),
        CompileType::Ref(_)
    ) {
        let ty = right.ty.make_ref(symbols, false);
        let input = Box::new(right.into_input(right_span)?.source);
        right = ResolvedOperand::value(
            OperandSource::Unary {
                op: Operator::AddressOf,
                input,
                ty,
                span: right_span,
            },
            ty,
        );
    }
    interface::method_values(
        config,
        left,
        left_span,
        index,
        generic,
        false,
        vec![],
        vec![(right_span, right)],
        false,
        span,
        symbols,
        context,
    )
}

pub(super) fn infix(
    config: &mut Config,
    operands: Vec<(ResolvedOperand, Span)>,
    operators: &[Operator],
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    let mut pending = Vec::new();
    let mut operands = operands.into_iter();
    for step in infix_steps(operators) {
        match step {
            InfixStep::Operand(_) => pending.push(operands.next().unwrap()),
            InfixStep::BeforeRight(_) => (),
            InfixStep::Apply(op) => {
                let right: (ResolvedOperand, Span) = pending.pop().unwrap();
                let left = pending.pop().unwrap();
                let span = (left.1.start..right.1.end).into();
                let value = if unit(left.0.ty, symbols) || unit(right.0.ty, symbols) {
                    resolve(config, left, op, right, span, symbols, context)?
                } else {
                    binary::resolve_native(
                        config,
                        vec![left, right],
                        vec![op.clone()],
                        span,
                        symbols,
                        None,
                    )?
                };
                pending.push((value, span));
            }
        }
    }
    Ok(pending.pop().unwrap().0)
}

pub(super) fn unit(ty: TypeIndex, symbols: &dyn Resolution) -> bool {
    !ty.is_empty()
        && matches!(symbols.get_type(ty).unqualified(symbols), CompileType::Unit(unit) if unit.variant.is_none())
}

fn reject<T>(config: &mut Config, span: Span, reason: impl Into<String>) -> Result<T, EirError> {
    invalid_operator(config, span, reason);
    Err(EirError { span })
}
