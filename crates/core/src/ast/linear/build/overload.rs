use super::*;
use crate::ast::{
    attribute::{invalid_operator, validate::unit_origin},
    generic::{Constraints, GenericTypeRequire},
    operand::{InfixStep, infix_steps},
    symbols::resolver::{bound_accessible, interface_accessible},
    types::CompileType,
};

pub(crate) fn call_target(
    ty: TypeIndex,
    symbols: &dyn Resolution,
) -> Option<(crate::ast::arena::InterfaceIndex, bool)> {
    let (file, owner) = unit_origin(ty, symbols)?;
    let [target] = symbols
        .table(file)
        .operator_interfaces
        .get(&(owner.to_owned(), Operator::Call))?
        .as_slice()
    else {
        return None;
    };
    Some(*target)
}

pub(super) fn call_accessible(
    ty: TypeIndex,
    index: crate::ast::arena::InterfaceIndex,
    generic: bool,
    config: &Config,
    symbols: &dyn Resolution,
    context: Option<&StatementContext>,
) -> bool {
    interface_accessible(config, symbols, index, generic, false)
        || bound_accessible(
            context,
            symbols,
            ty,
            index,
            generic,
            crate::ast::types::callable::is_call_bound,
        )
}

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
        (vec![(right_span, right)], Default::default()),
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

/// Convert one overloaded access to an ordinary reference-returning method call.
/// The caller performs the native projection, never another overload lookup.
pub(super) fn deref_ref(
    config: &mut Config,
    base: ResolvedOperand,
    span: Span,
    access: Access<'_>,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    let Some((file, owner)) = unit_origin(base.ty, symbols) else {
        return Ok(base);
    };
    let owner = owner.to_owned();
    let lookup = |symbols: &dyn Resolution, op| {
        symbols
            .table(file)
            .operator_interfaces
            .get(&(owner.clone(), op))
            .and_then(|v| v.first())
            .copied()
    };
    let Some(shared) = lookup(symbols, Operator::Dereference) else {
        return Ok(base);
    };
    let write = match access {
        Access::Read => false,
        Access::Write => true,
        _ => {
            // Choose the receiver before emitting either call. In particular,
            // a shared method must not borrow a writable wrapper exclusively.
            let method = symbols.get_interface(shared.0, shared.1);
            let mut result = method.ret_type.unwrap();
            if shared.1 && result.is_generic(symbols) {
                let (template, names) = (method.owner, method.generic_map.clone());
                let bindings = crate::infer::result_bindings(template, base.ty, &names, symbols);
                result = result
                    .instantiation(
                        config,
                        &bindings,
                        symbols,
                        context.and_then(|c| c.instantiation_actives()),
                        span,
                    )
                    .ok_or(EirError { span })?;
            }
            let target = result.deref(symbols).expect("validated Deref return");
            method_writes(target, access, symbols)
        }
    };
    let (op, (index, generic)) = if write {
        let Some(method) = lookup(symbols, Operator::DerefMut) else {
            return reject(
                config,
                span,
                format!("{owner} requires DerefMut for writable access"),
            );
        };
        (Operator::DerefMut, method)
    } else {
        (Operator::Dereference, shared)
    };
    if !interface_accessible(config, symbols, index, generic, false)
        && !bound_accessible(
            context,
            symbols,
            base.ty,
            index,
            generic,
            |requirement| matches!(requirement, Constraints::Type(GenericTypeRequire::Operator(tag)) if *tag == op),
        )
    {
        return Err(illegal(
            config,
            IllegalUseError::MemberAccessViolation,
            span,
        ));
    }
    interface::method_values(
        config,
        base,
        span,
        index,
        generic,
        false,
        vec![],
        Default::default(),
        false,
        span,
        symbols,
        context,
    )
}

// Follow the explicit projections between the overloaded access and the
// method. No user code runs here, and no extra dereference is inserted.
fn method_writes(mut ty: TypeIndex, mut access: Access<'_>, symbols: &mut dyn Resolution) -> bool {
    loop {
        match access {
            Access::Call => {
                return call_target(ty, symbols)
                    .is_some_and(|(i, g)| symbols.get_interface(i, g).receiver.mutable());
            }
            Access::Method(name) => {
                if let CompileType::Unit(unit) = symbols.get_type(ty).unqualified(symbols)
                    && let Some(field) = unit.get_member(name)
                {
                    ty = field.member_type;
                    access = Access::Call;
                    continue;
                }
                let owner = ty.with_immutability(false, symbols);
                return crate::ast::symbols::resolver::associated_candidate(owner, name, symbols)
                    .is_some_and(|(i, g)| symbols.get_interface(i, g).receiver.mutable());
            }
            Access::Field(field, next) => {
                let CompileType::Unit(unit) = symbols.get_type(ty).unqualified(symbols) else {
                    return false;
                };
                let Some(member) = unit.get_member(field) else {
                    return false;
                };
                ty = member.member_type;
                access = *next;
            }
            Access::Element(next) => {
                let CompileType::List(list) = symbols.get_type(ty).unqualified(symbols) else {
                    return false;
                };
                ty = list.element_type;
                access = *next;
            }
            Access::Read => return false,
            Access::Write => return true,
        }
    }
}
