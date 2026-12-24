use super::*;
use crate::ast::{
    builtins::{AtomicOp, Builtin, BuiltinDefinition, Order},
    types::CompilerTypes,
};
use crate::builtin::atomic_error;
use mlc_builtin::invoke::atomic;

type Argument = (ResolvedOperand, Span);
fn order(
    config: &mut Config,
    expected: TypeIndex,
    (mut value, at): Argument,
    symbols: &dyn SymbolLookup,
) -> Result<Order, ElirError> {
    if !value.ty.is_empty()
        && symbols.get_type(value.ty).unqualified(symbols)
            == symbols.get_type(expected).unqualified(symbols)
        && let Some(ConstantData::Scalar(c)) = value.take_constant(config, symbols)
        && let Some(order) = atomic::order(&c.value)
    {
        return Ok(order);
    }
    Err(illegal(config, IllegalUseError::AtomicOrderConstant, at))
}
pub(super) fn lower(
    config: &mut Config,
    def: &BuiltinDefinition,
    order_type: TypeIndex,
    mut args: Vec<Argument>,
    span: Span,
    symbols: &dyn SymbolLookup,
) -> Result<ResolvedOperand, ElirError> {
    let Builtin::Atomic(op) = def.kind else {
        unreachable!()
    };
    debug_assert_eq!(args.len(), def.arguments);

    let storage = atomic::storage::<CompilerTypes>(args[0].0.ty, symbols)
        .map_err(|error| illegal(config, atomic_error(def, error), args[0].1))?;
    let last = args.pop().unwrap();
    let at = last.1;
    let ord = order(config, order_type, last, symbols)?;
    let success = if op == AtomicOp::CompareExchange {
        Some(order(config, order_type, args.pop().unwrap(), symbols)?)
    } else {
        None
    };
    let op = atomic::instruction(op, ord, success)
        .map_err(|error| illegal(config, atomic_error(def, error), at))?;
    let ty = storage.ty;
    let mut args = args.into_iter();
    let (receiver, at) = args.next().unwrap();
    let mut values = vec![receiver.into_input(at)?];
    for (v, at) in args {
        values.push(call::argument(config, v, ty, at, span, symbols)?);
    }

    let (source, result) = storage.lower(op, values, span);
    Ok(ResolvedOperand::value(
        source,
        result.unwrap_or_else(TypeIndex::empty),
    ))
}
