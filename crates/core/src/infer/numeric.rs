//! Value-aware scalar initialization. Runtime conversions must preserve the full domain.
use crate::ast::operand::ConstValue;
use crate::ast::{
    TypeIndex,
    types::{
        CompileType,
        base_type::{BaseType, DataType},
    },
};

use crate::constant_eval::scalar::Number;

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
    let CompileType::Base(from) = symbols.get_type(literal.ty).unqualified(symbols) else {
        return None;
    };
    let CompileType::Base(to) = symbols.get_type(target).unqualified(symbols) else {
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
    let CompileType::Base(to) = symbols.get_type(target).unqualified(symbols) else {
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
    let CompileType::Base(base) = symbols.get_type(value.ty).unqualified(symbols) else {
        return None;
    };
    if !numeric(base) {
        return None;
    }
    Number::parse(&value.value, base)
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
            value.is_nan() || target.bits() == 64 || *value == *value as f32 as f64
        }
        _ => false,
    }
}

pub(crate) fn integer_fits(value: i128, target: &BaseType) -> bool {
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

pub(crate) fn narrows_float(
    actual: TypeIndex,
    target: TypeIndex,
    symbols: &dyn crate::ast::symbols::Resolution,
) -> bool {
    matches!((symbols.get_type(actual).unqualified(symbols),symbols.get_type(target).unqualified(symbols)),
(CompileType::Base(from),CompileType::Base(to)) if float_narrows(from,to))
}

pub(crate) fn is_numeric(ty: TypeIndex, symbols: &dyn crate::ast::symbols::Resolution) -> bool {
    !ty.is_empty()
        && matches!(symbols.get_type(ty).unqualified(symbols), CompileType::Base(base) if numeric(base))
}

/// Comparisons must widen an unsuffixed integer before lowering can truncate it.
pub(crate) fn comparison_literal(
    literal: &ConstValue,
    symbols: &dyn crate::ast::symbols::Resolution,
) -> Option<(i128, TypeIndex)> {
    let CompileType::Base(base) = symbols.get_type(literal.ty).unqualified(symbols) else {
        return None;
    };
    if base.data_type() != DataType::Integer || base.bits() != 32 || !base.signed() {
        return None;
    }
    let value = literal.value.parse::<i128>().ok()?;
    if integer_fits(value, base) {
        return None;
    }
    Some((
        value,
        symbols.get_base(DataType::Integer, 64, value <= i64::MAX as i128),
    ))
}

/// For arithmetic, prefer the first runtime integer and use a literal only as fallback.
pub(crate) fn integer_target(
    operands: impl Iterator<Item = (TypeIndex, bool)>,
    symbols: &dyn crate::ast::symbols::Resolution,
) -> Option<TypeIndex> {
    let mut fallback = None;
    for (ty, constant) in operands {
        if ty.is_empty() || !ty.is_integer(symbols) {
            continue;
        }
        if !constant {
            return Some(ty);
        }
        fallback.get_or_insert(ty);
    }
    fallback
}

use crate::ast::symbols::Resolution;
use crate::diagnostic::error::IllegalUseError;

/// Arguments allow width promotion only for integer literals. Assignments
/// separately check whether a constant is exactly representable.
pub(crate) fn accepts_argument(
    actual: TypeIndex,
    target: TypeIndex,
    literal: bool,
    symbols: &dyn Resolution,
) -> bool {
    !actual.is_empty()
        && (target.type_check(false, &actual, symbols)
            || (crate::ast::dispatch::pointer(target, symbols).is_some()
                && target.type_check(true, &actual, symbols))
            || (literal
                && actual.is_integer(symbols)
                && target.is_integer(symbols)
                && target.size(symbols) >= actual.size(symbols)))
}

pub(crate) fn changes_number(
    actual: TypeIndex,
    target: TypeIndex,
    symbols: &dyn Resolution,
) -> bool {
    is_numeric(actual, symbols)
        && is_numeric(target, symbols)
        && symbols.get_type(actual).unqualified(symbols)
            != symbols.get_type(target).unqualified(symbols)
}

pub(crate) fn deferred_conversion(
    actual: TypeIndex,
    target: TypeIndex,
    symbols: &dyn Resolution,
) -> bool {
    !target.type_check(true, &actual, symbols) && !narrows_float(actual, target, symbols)
}

pub(crate) fn initialize_literal(
    literal: &ConstValue,
    actual: TypeIndex,
    target: TypeIndex,
    symbols: &dyn Resolution,
) -> Result<ConstValue, IllegalUseError> {
    if actual.is_integer(symbols)
        && target.is_integer(symbols)
        && let Ok(value) = literal.value.parse::<i128>()
    {
        integer_range(value, target, symbols)?;
    }
    if narrows_float(actual, target, symbols) {
        return Err(IllegalUseError::TypeMismatched {
            expected: target.format(symbols),
            found: actual.format(symbols),
        });
    }
    normalize_scalar(literal, target, symbols).ok_or_else(|| IllegalUseError::NumericConstantLoss {
        target: target.format(symbols),
    })
}
pub(crate) fn integer_range(
    value: i128,
    target: TypeIndex,
    symbols: &dyn Resolution,
) -> Result<(), IllegalUseError> {
    let CompileType::Base(ty) = symbols.get_type(target).unqualified(symbols) else {
        unreachable!("integer target has a base type")
    };
    debug_assert_eq!(ty.data_type(), DataType::Integer);
    if integer_fits(value, ty) {
        Ok(())
    } else {
        Err(IllegalUseError::IntegerConstantOutOfRange {
            value: value.to_string(),
            target: ty.format(),
        })
    }
}

pub(crate) enum Conversion {
    Identity,
    Numeric,
}

pub(crate) fn runtime_conversion(
    actual: TypeIndex,
    target: TypeIndex,
    symbols: &dyn Resolution,
) -> Result<Conversion, IllegalUseError> {
    if actual.is_empty() || !target.type_check(true, &actual, symbols) {
        return Err(IllegalUseError::TypeMismatched {
            expected: target.format(symbols),
            found: if actual.is_empty() {
                "void".into()
            } else {
                actual.format(symbols)
            },
        });
    }
    if actual != target && is_numeric(actual, symbols) && is_numeric(target, symbols) {
        Ok(Conversion::Numeric)
    } else {
        Ok(Conversion::Identity)
    }
}
