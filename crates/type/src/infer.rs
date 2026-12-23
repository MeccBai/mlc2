//! Type inference over a type store. Symbol resolution stays in the caller.
use crate::{CompileType, DataType, Lookup, Model};
use mlc_syntax::operators::Operator;

pub mod calls;
pub mod generics;
pub mod numeric;

/// Operations that require access to the compiler's interned type identities.
pub trait Facts<M: Model>: Lookup<M> {
    fn template_of(unit: &M::UnitType) -> Option<M::UnitIndex>;
    fn base_type(&self, data: DataType, bits: usize, signed: bool) -> M::TypeIndex;
    fn dispatch_pointer(&self, ty: M::TypeIndex) -> bool;
}
pub trait Context<M: Model>: Facts<M> {
    fn mutable_type(&mut self, ty: M::TypeIndex) -> M::TypeIndex;
    fn reference(&mut self, ty: M::TypeIndex, mutable: bool) -> M::TypeIndex;
    fn dereferenced(&mut self, ty: M::TypeIndex) -> M::TypeIndex;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueCategory {
    Value,
    Place { mutable: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Inferred<I> {
    pub ty: I,
    pub category: ValueCategory,
}

pub fn application<M: Model, C: Facts<M> + ?Sized>(
    ty: M::TypeIndex,
    symbols: &C,
) -> Option<M::UnitIndex> {
    if M::is_empty(ty) {
        return None;
    }
    match symbols.get_type(ty).unqualified(symbols) {
        CompileType::Unit(unit) => C::template_of(unit),
        _ => None,
    }
}

pub enum UnionTemplate {
    Missing,
    Unique(usize),
    Ambiguous,
}

/// Match against the entire union, independent of branch order.
pub fn union_template<M: Model, C: Facts<M> + ?Sized>(
    template: Option<M::UnitIndex>,
    candidates: &[M::TypeIndex],
    symbols: &C,
) -> UnionTemplate {
    let Some(template) = template else {
        return UnionTemplate::Missing;
    };
    let mut matches = candidates
        .iter()
        .enumerate()
        .filter(|&(_, &ty)| application::<M, C>(ty, symbols) == Some(template));
    match (matches.next(), matches.next()) {
        (None, _) => UnionTemplate::Missing,
        (Some((tag, _)), None) => UnionTemplate::Unique(tag),
        _ => UnionTemplate::Ambiguous,
    }
}

pub fn operator_type<M: Model, C: Context<M> + ?Sized>(
    op: &Operator,
    operand: M::TypeIndex,
    symbols: &mut C,
) -> Inferred<M::TypeIndex> {
    let mut category = ValueCategory::Value;
    let ty = match op {
        Operator::EnumValue => match symbols.get_type(operand).unqualified(symbols) {
            CompileType::Enum(value) => value.underlying,
            _ => unreachable!("enum value requires an enum"),
        },
        Operator::BitPattern => {
            let CompileType::Base(base) = symbols.get_type(operand).unqualified(symbols) else {
                unreachable!("bit pattern requires a base type")
            };
            if base.data_type() == DataType::Boolean {
                symbols.mutable_type(operand)
            } else {
                symbols.base_type(DataType::Integer, base.bits(), false)
            }
        }
        Operator::AddressOf => symbols.reference(operand, false),
        Operator::MutOf => symbols.reference(operand, true),
        Operator::Dereference => {
            let CompileType::Ref(reference) = symbols.get_type(operand).unqualified(symbols) else {
                unreachable!("checked dereference requires a reference");
            };
            category = ValueCategory::Place {
                mutable: reference.mut_base,
            };
            symbols.dereferenced(operand)
        }
        _ => operand,
    };
    Inferred { ty, category }
}

pub fn binary_result<M: Model, C: Facts<M> + ?Sized>(
    operators: &[Operator],
    first: M::TypeIndex,
    symbols: &C,
) -> M::TypeIndex {
    if operators
        .iter()
        .rev()
        .min_by_key(|op| op.precedence())
        .is_some_and(|op| op.changes_binary_result_type())
    {
        symbols.base_type(DataType::Boolean, 1, false)
    } else {
        first
    }
}
