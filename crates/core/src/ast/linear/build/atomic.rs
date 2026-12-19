use super::*;
use crate::ast::{
    attribute::UnitAttribute,
    builtins::{AtomicInstruction as Inst, AtomicOp, Builtin, FUNCTIONS, Order},
    linear::Intrinsic,
    types::CompileType,
};

type Argument = (ResolvedOperand, Span);

fn order(
    config: &mut Config,
    expected: TypeIndex,
    (mut value, at): Argument,
    symbols: &dyn Resolution,
) -> Result<Order, EirError> {
    if !value.ty.is_empty()
        && symbols.get_type(value.ty).unqualified(symbols)
            == symbols.get_type(expected).unqualified(symbols)
        && let Some(ConstantData::Scalar(c)) = value.take_constant(config, symbols)
    {
        return Ok(match c.value.as_str() {
            "0" => Order::Relaxed,
            "1" => Order::Acquire,
            "2" => Order::Release,
            "3" => Order::AcqRel,
            "4" => Order::SeqCst,
            _ => return Err(illegal(config, IllegalUseError::AtomicOrderConstant, at)),
        });
    }
    Err(illegal(config, IllegalUseError::AtomicOrderConstant, at))
}

fn instruction(
    config: &mut Config,
    op: AtomicOp,
    order_type: TypeIndex,
    args: &mut Vec<Argument>,
    symbols: &dyn Resolution,
) -> Result<Inst, EirError> {
    use Order::*;
    let last = args.pop().unwrap();
    let at = last.1;
    let ord = order(config, order_type, last, symbols)?;
    Ok(match op {
        AtomicOp::Load if matches!(ord, Relaxed | Acquire | SeqCst) => Inst::Load(ord),
        AtomicOp::Store if matches!(ord, Relaxed | Release | SeqCst) => Inst::Store(ord),
        AtomicOp::Load | AtomicOp::Store => {
            return Err(illegal(config, IllegalUseError::InvalidAtomicOrder, at));
        }
        AtomicOp::Swap => Inst::Swap(ord),
        AtomicOp::Add => Inst::Add(ord),
        AtomicOp::Sub => Inst::Sub(ord),
        AtomicOp::CompareExchange => {
            let success = order(config, order_type, args.pop().unwrap(), symbols)?;
            if !matches!(
                (success, ord),
                (_, Relaxed) | (Acquire | AcqRel | SeqCst, Acquire) | (SeqCst, SeqCst)
            ) {
                return Err(illegal(config, IllegalUseError::InvalidFailureOrder, at));
            }
            Inst::CompareExchange {
                success,
                failure: ord,
            }
        }
    })
}

pub(super) fn lower(
    config: &mut Config,
    op: AtomicOp,
    order_type: TypeIndex,
    mut args: Vec<Argument>,
    span: Span,
    symbols: &dyn Resolution,
) -> Result<ResolvedOperand, EirError> {
    let def = FUNCTIONS
        .iter()
        .find(|f| f.kind == Builtin::Atomic(op))
        .unwrap();
    if args.len() != def.arguments {
        return Err(illegal(
            config,
            IllegalUseError::ArgumentCountMismatch,
            span,
        ));
    }
    let invalid = |config: &mut Config| {
        illegal(
            config,
            IllegalUseError::InvalidBuiltinArgument {
                name: def.name.into(),
            },
            args[0].1,
        )
    };
    let source = args[0].0.ty;
    if source.is_empty() {
        return Err(invalid(config));
    }
    let CompileType::Ref(reference) = symbols.get_type(source).unqualified(symbols) else {
        return Err(invalid(config));
    };
    let CompileType::Unit(unit) = symbols.get_type(reference.base).unqualified(symbols) else {
        return Err(invalid(config));
    };
    if reference.level != 1
        || reference.ownership
        || !unit.attributes.contains(&UnitAttribute::Atomic)
    {
        return Err(invalid(config));
    }
    // These intrinsics operate on the integer at offset zero. A union starts
    // with its discriminant, not the storage of its first candidate.
    let Some(field) = unit.members.first() else {
        return Err(illegal(config, IllegalUseError::InvalidAtomic, args[0].1));
    };
    let ty = field.member_type;
    if unit.variant.is_some()
        || !ty.is_integer(symbols)
        || !matches!(ty.size(symbols), 1 | 2 | 4 | 8)
    {
        return Err(illegal(config, IllegalUseError::InvalidAtomic, args[0].1));
    }
    let CompileType::Base(base) = symbols.get_type(ty).unqualified(symbols) else {
        return Err(invalid(config));
    };
    let op = instruction(config, op, order_type, &mut args, symbols)?;
    let result_type = (!matches!(op, Inst::Store(_))).then_some(ty);
    let op = Intrinsic::Atomic {
        op,
        bits: base.bits() as u32,
        signed: base.signed(),
    };
    let mut args = args.into_iter();
    let (receiver, at) = args.next().unwrap();
    let mut values = vec![receiver.into_input(at)?];
    for (v, at) in args {
        values.push(call::argument(config, v, ty, at, span, symbols)?);
    }
    Ok(ResolvedOperand::value(
        OperandSource::Intrinsic {
            result_type,
            op,
            values,
            span,
        },
        result_type.unwrap_or_else(TypeIndex::empty),
    ))
}
