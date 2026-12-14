use super::*;
use crate::ast::{
    attribute::UnitAttribute,
    builtins::{AtomicInstruction as Inst, AtomicOp, Builtin, FUNCTIONS, Order},
    linear::Intrinsic,
    types::CompileType,
};

pub(super) fn method(name: &str) -> Option<AtomicOp> {
    let member = name.strip_prefix("std::atomic::AtomicNumeric::")?;
    FUNCTIONS.iter().find_map(|f| match f.kind {
        Builtin::Atomic(op) if f.name.strip_prefix("std::atomic::") == Some(member) => Some(op),
        _ => None,
    })
}

type Argument = (ResolvedOperand, Span);

fn order(
    config: &mut Config,
    (mut value, at): Argument,
    symbols: &dyn Resolution,
) -> Result<Order, EirError> {
    if !value.ty.is_empty()
        && let CompileType::Enum(e) = symbols.get_type(value.ty).unqualified()
        && e.name == "std::atomic::Order"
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
    args: &mut Vec<Argument>,
    symbols: &dyn Resolution,
) -> Result<Inst, EirError> {
    use Order::*;
    let last = args.pop().unwrap();
    let at = last.1;
    let ord = order(config, last, symbols)?;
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
            let success = order(config, args.pop().unwrap(), symbols)?;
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
    let CompileType::Ref(reference) = symbols.get_type(source).unqualified() else {
        return Err(invalid(config));
    };
    let CompileType::Unit(unit) = symbols.get_type(reference.base).unqualified() else {
        return Err(invalid(config));
    };
    if reference.level != 1
        || reference.ownership
        || !unit.attributes.contains(&UnitAttribute::Atomic)
    {
        return Err(invalid(config));
    }
    let ty = unit.members[0].member_type;
    let CompileType::Base(base) = symbols.get_type(ty).unqualified() else {
        return Err(invalid(config));
    };
    let op = instruction(config, op, &mut args, symbols)?;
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
