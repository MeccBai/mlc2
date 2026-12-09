//! Value-aware scalar initialization. Runtime conversions must preserve the full domain.
use crate::ast::operand::ConstValue;
use crate::ast::{
    TypeIndex,
    types::{
        CompileType,
        base_type::{BaseType, DataType},
    },
};

enum Number {
    Integer(i128),
    Float(f64),
}

pub(crate) fn float_narrows(from: &BaseType, to: &BaseType) -> bool {
    from.data_type() == DataType::Float
        && to.data_type() == DataType::Float
        && from.bits() > to.bits()
}

fn numeric(ty: &BaseType) -> bool {
    matches!(ty.data_type(), DataType::Integer | DataType::Float)
}

pub(crate) fn normalize_scalar(
    literal: &ConstValue,
    target: TypeIndex,
    symbols: &(impl crate::ast::types::TypeLookup + ?Sized),
) -> Option<ConstValue> {
    let CompileType::Base(from) = symbols.get_type(literal.ty).unqualified() else {
        return None;
    };
    let CompileType::Base(to) = symbols.get_type(target).unqualified() else {
        return None;
    };
    if float_narrows(from, to) {
        return None;
    }
    normalize_number(scalar_number(literal, symbols)?, target, symbols)
}

fn normalize_number(
    value: Number,
    target: TypeIndex,
    symbols: &(impl crate::ast::types::TypeLookup + ?Sized),
) -> Option<ConstValue> {
    let CompileType::Base(to) = symbols.get_type(target).unqualified() else {
        return None;
    };
    if !numeric(to) || !representable(&value, to) {
        return None;
    }
    let value = match (value, to.data_type()) {
        (Number::Integer(value), DataType::Integer) => value.to_string(),
        (Number::Float(value), DataType::Integer) => (value as i128).to_string(),
        (Number::Integer(value), DataType::Float) => (value as f64).to_string(),
        (Number::Float(value), DataType::Float) => value.to_string(),
        _ => unreachable!("numeric target checked"),
    };
    Some(ConstValue { value, ty: target })
}

fn scalar_number(
    value: &ConstValue,
    symbols: &(impl crate::ast::types::TypeLookup + ?Sized),
) -> Option<Number> {
    if value.ty.is_empty() {
        return None;
    }
    let CompileType::Base(base) = symbols.get_type(value.ty).unqualified() else {
        return None;
    };
    match base.data_type() {
        DataType::Integer => value.value.parse().ok().map(Number::Integer),
        DataType::Float => value.value.parse::<f64>().ok().map(|value| {
            Number::Float(if base.bits() == 32 {
                value as f32 as f64
            } else {
                value
            })
        }),
        _ => None,
    }
}

fn representable(value: &Number, target: &BaseType) -> bool {
    match (value, target.data_type()) {
        (Number::Integer(value), DataType::Integer) => integer_fits(*value, target),
        (Number::Float(value), DataType::Integer) => {
            value.is_finite() && value.fract() == 0.0 && integer_fits(*value as i128, target)
        }
        (Number::Integer(value), DataType::Float) => {
            let magnitude = value.unsigned_abs();
            let significant = if magnitude == 0 {
                0
            } else {
                128 - magnitude.leading_zeros() - magnitude.trailing_zeros()
            };
            significant <= if target.bits() == 32 { 24 } else { 53 }
        }
        (Number::Float(value), DataType::Float) => {
            value.is_finite() && (target.bits() == 64 || *value == *value as f32 as f64)
        }
        _ => false,
    }
}

fn integer_fits(value: i128, target: &BaseType) -> bool {
    let (min, max) = if target.signed() {
        (
            -(1i128 << (target.bits() - 1)),
            (1i128 << (target.bits() - 1)) - 1,
        )
    } else {
        (0, (1i128 << target.bits()) - 1)
    };
    (min..=max).contains(&value)
}
