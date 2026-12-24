//! Decode and validate memory orders and the storage operated on by atomic intrinsics.
use crate::{AtomicInstruction as Inst, AtomicOp, Order};
use mlc_core::{
    CompileType, DataType, Lookup, Model,
    ir::{self, Intrinsic, OperandInput, OperandSource},
};
use mlc_syntax::parser::out::Span;

pub fn order(value: &str) -> Option<Order> {
    Some(match value {
        "0" => Order::Relaxed,
        "1" => Order::Acquire,
        "2" => Order::Release,
        "3" => Order::AcqRel,
        "4" => Order::SeqCst,
        _ => return None,
    })
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    InvalidOrder,
    InvalidFailure,
    InvalidReceiver,
    InvalidStorage,
}

pub fn instruction(op: AtomicOp, ord: Order, success: Option<Order>) -> Result<Inst, Error> {
    use Order::*;
    Ok(match op {
        AtomicOp::Load if matches!(ord, Relaxed | Acquire | SeqCst) => Inst::Load(ord),
        AtomicOp::Store if matches!(ord, Relaxed | Release | SeqCst) => Inst::Store(ord),
        AtomicOp::Load | AtomicOp::Store => {
            return Err(Error::InvalidOrder);
        }
        AtomicOp::Swap => Inst::Swap(ord),
        AtomicOp::Add => Inst::Add(ord),
        AtomicOp::Sub => Inst::Sub(ord),
        AtomicOp::CompareExchange => {
            let success = success.ok_or(Error::InvalidOrder)?;
            if !matches!(
                (success, ord),
                (_, Relaxed) | (Acquire | AcqRel | SeqCst, Acquire) | (SeqCst, SeqCst)
            ) {
                return Err(Error::InvalidFailure);
            }
            Inst::CompareExchange {
                success,
                failure: ord,
            }
        }
    })
}

pub struct Storage<T> {
    pub ty: T,
    bits: u32,
    signed: bool,
}

pub fn storage<M: Model>(
    source: M::TypeIndex,
    symbols: &dyn Lookup<M>,
) -> Result<Storage<M::TypeIndex>, Error> {
    let base = receiver::<M>(source, symbols)?;
    let CompileType::Unit(unit) = symbols.get_type(base).unqualified(symbols) else {
        return Err(Error::InvalidReceiver);
    };
    layout::<M>(member::<M>(unit)?, symbols)
}

// A definition can validate the reference and the declaration before the
// actual storage type has a layout. Only materialized calls need all three.
pub fn receiver<M: Model>(
    source: M::TypeIndex,
    symbols: &dyn Lookup<M>,
) -> Result<M::TypeIndex, Error> {
    if M::is_empty(source) {
        return Err(Error::InvalidReceiver);
    }
    let CompileType::Ref(reference) = symbols.get_type(source).unqualified(symbols) else {
        return Err(Error::InvalidReceiver);
    };
    if reference.level != 1 || reference.ownership {
        return Err(Error::InvalidReceiver);
    }
    Ok(reference.base)
}

pub fn member<M: Model>(unit: &M::UnitType) -> Result<M::TypeIndex, Error> {
    let unit = M::unit(unit);
    if !unit.atomic {
        return Err(Error::InvalidReceiver);
    }
    // A union starts with its discriminant, not the storage of its first candidate.
    if unit.variant.is_some() {
        return Err(Error::InvalidStorage);
    }
    unit.members
        .first()
        .map(|m| m.member_type)
        .ok_or(Error::InvalidStorage)
}

pub fn layout<M: Model>(
    ty: M::TypeIndex,
    symbols: &dyn Lookup<M>,
) -> Result<Storage<M::TypeIndex>, Error> {
    let CompileType::Base(base) = symbols.get_type(ty).unqualified(symbols) else {
        return Err(Error::InvalidStorage);
    };
    if base.data_type() != DataType::Integer || !matches!(base.size(), 1 | 2 | 4 | 8) {
        return Err(Error::InvalidStorage);
    }
    Ok(Storage {
        ty,
        bits: base.bits() as u32,
        signed: base.signed(),
    })
}

impl<T: Copy> Storage<T> {
    pub fn lower<I: ir::Model<TypeIndex = T>>(
        self,
        op: Inst,
        values: Vec<OperandInput<I>>,
        span: Span,
    ) -> (OperandSource<I>, Option<T>) {
        let result_type = (!matches!(op, Inst::Store(_))).then_some(self.ty);
        let op = Intrinsic::Atomic {
            op,
            bits: self.bits,
            signed: self.signed,
        };
        (
            OperandSource::Intrinsic {
                result_type,
                op,
                values,
                span,
            },
            result_type,
        )
    }
}

#[test]
fn load_and_store_have_different_orders() {
    assert_eq!(
        instruction(AtomicOp::Load, Order::Release, None),
        Err(Error::InvalidOrder)
    );
    assert_eq!(
        instruction(AtomicOp::Store, Order::Acquire, None),
        Err(Error::InvalidOrder)
    );
    assert_eq!(
        instruction(AtomicOp::Store, Order::Release, None),
        Ok(Inst::Store(Order::Release))
    );
}

#[test]
fn compare_exchange_failure_must_not_exceed_success() {
    assert_eq!(
        instruction(
            AtomicOp::CompareExchange,
            Order::Acquire,
            Some(Order::Release)
        ),
        Err(Error::InvalidFailure)
    );
    assert!(
        instruction(
            AtomicOp::CompareExchange,
            Order::Acquire,
            Some(Order::AcqRel)
        )
        .is_ok()
    );
    assert_eq!(
        instruction(
            AtomicOp::CompareExchange,
            Order::Release,
            Some(Order::SeqCst)
        ),
        Err(Error::InvalidFailure)
    );
}
