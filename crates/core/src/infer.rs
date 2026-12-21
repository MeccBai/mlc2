//! Type inference for operations, generic calls and aggregate initializers.
use crate::ast::TypeIndex;

mod calls;
pub(crate) mod generics;
pub(crate) mod numeric;
use crate::ast::{
    symbols::Resolution,
    types::{CompileType, base_type::DataType},
};
pub(crate) use calls::{
    Bindings, aggregate_bindings, associated_bindings, call_bindings, result_bindings,
};
use mlc_syntax::operators::Operator;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueCategory {
    Value,
    Place { mutable: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Inferred {
    pub ty: TypeIndex,
    pub category: ValueCategory,
}

pub(crate) fn application(
    ty: TypeIndex,
    symbols: &dyn Resolution,
) -> Option<crate::ast::generic::UnitIndex> {
    if ty.is_empty() {
        return None;
    }
    match symbols.get_type(ty).unqualified(symbols) {
        CompileType::Unit(unit) => unit.application.as_ref().map(|app| app.template),
        _ => None,
    }
}

pub(crate) enum UnionTemplate {
    Missing,
    Unique(usize),
    Ambiguous,
}

/// Match against the entire union, independent of branch order.
pub(crate) fn union_template(
    template: Option<crate::ast::generic::UnitIndex>,
    candidates: &[TypeIndex],
    symbols: &dyn Resolution,
) -> UnionTemplate {
    let Some(template) = template else {
        return UnionTemplate::Missing;
    };
    let mut matches = candidates
        .iter()
        .enumerate()
        .filter(|&(_, &ty)| application(ty, symbols) == Some(template));
    match (matches.next(), matches.next()) {
        (None, _) => UnionTemplate::Missing,
        (Some((tag, _)), None) => UnionTemplate::Unique(tag),
        _ => UnionTemplate::Ambiguous,
    }
}

pub(crate) fn operator_type(
    op: &Operator,
    operand: TypeIndex,
    symbols: &mut dyn Resolution,
) -> Inferred {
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
                operand.with_immutability(false, symbols)
            } else {
                symbols.get_base(DataType::Integer, base.bits(), false)
            }
        }
        Operator::AddressOf => operand.make_ref(symbols, false),
        Operator::MutOf => operand.make_ref(symbols, true),
        Operator::Dereference => {
            let CompileType::Ref(reference) = symbols.get_type(operand).unqualified(symbols) else {
                unreachable!("checked dereference requires a reference");
            };
            category = ValueCategory::Place {
                mutable: reference.mut_base,
            };
            operand.deref(symbols).expect("checked reference base")
        }
        _ => operand,
    };
    Inferred { ty, category }
}

pub(crate) fn binary_result(
    operators: &[Operator],
    first: TypeIndex,
    symbols: &dyn Resolution,
) -> TypeIndex {
    if operators
        .iter()
        .rev()
        .min_by_key(|op| op.precedence())
        .is_some_and(|op| op.changes_binary_result_type())
    {
        symbols.get_base(DataType::Boolean, 1, false)
    } else {
        first
    }
}
