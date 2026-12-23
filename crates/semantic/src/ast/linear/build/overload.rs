use super::*;
use crate::ast::symbols::SymbolLookup;
use crate::ast::{
    attribute::{invalid_operator, validate::unit_origin},
    symbols::resolver::{guaranteed, interface_accessible},
    types::CompileType,
};

pub(crate) fn call_target(
    ty: TypeIndex,
    symbols: &dyn SymbolLookup,
) -> Option<(crate::ast::arena::InterfaceIndex, bool)> {
    let (file, owner) = unit_origin(ty, symbols)?;
    let [target] = symbols
        .symbols_in(file)
        .operators()
        .get(&(owner.to_owned(), Operator::Call))?
        .as_slice()
    else {
        return None;
    };
    Some(*target)
}

pub(super) fn resolve(
    config: &mut Config,
    left: (ResolvedOperand, Span),
    op: &Operator,
    right: (ResolvedOperand, Span),
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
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
    let operators = symbols.symbols_in(file).operators();
    let candidates = if *op == Operator::Index
        && left.is_writable(symbols)
        && let Some(methods) = operators.get(&(owner.to_owned(), Operator::IndexMut))
    {
        Some(methods)
    } else {
        operators.get(&(owner.to_owned(), op.clone()))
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
        && !guaranteed(context, symbols, left.ty, index, generic)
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
    if method.environment != 0 && !context.is_some_and(|context| context.in_environment()) {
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
    context: Option<&dyn StatementView>,
) -> Result<ResolvedOperand, EirError> {
    mlc_expression::overload::infix(operands, operators, &mut |left, op, right, span| {
        if unit(left.0.ty, symbols) || unit(right.0.ty, symbols) {
            resolve(config, left, op, right, span, symbols, context)
        } else {
            binary::resolve_native(
                config,
                vec![left, right],
                vec![op.clone()],
                span,
                symbols,
                None,
            )
        }
    })
}
pub(super) fn unit(ty: TypeIndex, symbols: &dyn SymbolLookup) -> bool {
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
    context: Option<&dyn StatementView>,
) -> Result<ResolvedOperand, EirError> {
    let Some((file, owner)) = unit_origin(base.ty, symbols) else {
        return Ok(base);
    };
    let owner = owner.to_owned();
    let lookup = |symbols: &dyn SymbolLookup, op| {
        symbols
            .symbols_in(file)
            .operators()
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
            mlc_expression::overload::writes(target, access, &mut Receiver(symbols))
        }
    };
    let (index, generic) = if write {
        let Some(method) = lookup(symbols, Operator::DerefMut) else {
            return reject(
                config,
                span,
                format!("{owner} requires DerefMut for writable access"),
            );
        };
        method
    } else {
        shared
    };
    if !interface_accessible(config, symbols, index, generic, false)
        && !guaranteed(context, symbols, base.ty, index, generic)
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

struct Receiver<'a>(&'a mut dyn Resolution);
impl mlc_expression::overload::Receiver<TypeIndex> for Receiver<'_> {
    fn field(&self, ty: TypeIndex, name: &str) -> Option<TypeIndex> {
        let CompileType::Unit(unit) = self.0.get_type(ty).unqualified(self.0) else {
            return None;
        };
        Some(unit.get_member(name)?.member_type)
    }
    fn element(&self, ty: TypeIndex) -> Option<TypeIndex> {
        let CompileType::List(list) = self.0.get_type(ty).unqualified(self.0) else {
            return None;
        };
        Some(list.element_type)
    }
    fn call_mut(&self, ty: TypeIndex) -> bool {
        call_target(ty, self.0).is_some_and(|(i, g)| self.0.get_interface(i, g).receiver.mutable())
    }
    fn method_mut(&mut self, ty: TypeIndex, name: &str) -> bool {
        let owner = ty.with_immutability(false, self.0);
        crate::ast::symbols::resolver::associated_candidate(owner, name, self.0)
            .is_some_and(|(i, g)| self.0.get_interface(i, g).receiver.mutable())
    }
}
