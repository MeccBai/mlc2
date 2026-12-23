//! Value-aware scalar initialization. Runtime conversions must preserve the full domain.
use super::Facts;
use crate::TypeLayout;
use crate::{
    BaseType, CompileType, DataType, Lookup, Model,
    scalar::{Number, integer_fits, representable},
    type_check,
};

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    TypeMismatched,
    NumericConstantLoss,
    IntegerConstantOutOfRange(i128),
}

fn integer<M: Model>(index: M::TypeIndex, types: &(impl Lookup<M> + ?Sized)) -> bool {
    matches!(types.get_type(index).unqualified(types), CompileType::Base(base) if base.data_type() == DataType::Integer)
}

pub fn float_narrows(from: &BaseType, to: &BaseType) -> bool {
    from.data_type() == DataType::Float
        && to.data_type() == DataType::Float
        && from.bits() > to.bits()
}

fn numeric(ty: &BaseType) -> bool {
    matches!(ty.data_type(), DataType::Integer | DataType::Float)
}

pub fn normalize_scalar<M: Model>(
    literal: &str,
    literal_ty: M::TypeIndex,
    target: M::TypeIndex,
    symbols: &(impl Lookup<M> + ?Sized),
) -> Option<String> {
    let CompileType::Base(from) = symbols.get_type(literal_ty).unqualified(symbols) else {
        return None;
    };
    let CompileType::Base(to) = symbols.get_type(target).unqualified(symbols) else {
        return None;
    };
    if !numeric(from) || !numeric(to) || float_narrows(from, to) {
        return None;
    }
    let value = Number::parse(literal, from)?;
    if !representable(&value, to) {
        return None;
    }
    let value = match (value, to.data_type()) {
        (Number::Integer(value), DataType::Integer) => value.to_string(),
        (Number::Float(value), DataType::Integer) => (value as i128).to_string(),
        (Number::Integer(value), DataType::Float) => (value as f64).to_string(),
        (Number::Float(value), DataType::Float) => value.to_string(),
        _ => unreachable!("numeric target checked"),
    };
    Some(value)
}

pub fn narrows_float<M: Model>(
    actual: M::TypeIndex,
    target: M::TypeIndex,
    symbols: &(impl Lookup<M> + ?Sized),
) -> bool {
    let from = symbols.get_type(actual).unqualified(symbols);
    let to = symbols.get_type(target).unqualified(symbols);
    matches!((from, to), (CompileType::Base(from), CompileType::Base(to)) if float_narrows(from, to))
}

pub fn is_numeric<M: Model>(ty: M::TypeIndex, symbols: &(impl Lookup<M> + ?Sized)) -> bool {
    !M::is_empty(ty)
        && matches!(symbols.get_type(ty).unqualified(symbols), CompileType::Base(base) if numeric(base))
}

/// Comparisons must widen an unsuffixed integer before lowering can truncate it.
pub fn comparison_literal<M: Model>(
    literal: &str,
    literal_ty: M::TypeIndex,
    symbols: &(impl Facts<M> + ?Sized),
) -> Option<(i128, M::TypeIndex)> {
    let CompileType::Base(base) = symbols.get_type(literal_ty).unqualified(symbols) else {
        return None;
    };
    if base.data_type() != DataType::Integer || base.bits() != 32 || !base.signed() {
        return None;
    }
    let value = literal.parse::<i128>().ok()?;
    if integer_fits(value, base) {
        return None;
    }
    Some((
        value,
        symbols.base_type(DataType::Integer, 64, value <= i64::MAX as i128),
    ))
}

/// For arithmetic, prefer the first runtime integer and use a literal only as fallback.
pub fn integer_target<M: Model>(
    operands: impl Iterator<Item = (M::TypeIndex, bool)>,
    symbols: &(impl Lookup<M> + ?Sized),
) -> Option<M::TypeIndex> {
    let mut fallback = None;
    for (ty, constant) in operands {
        if M::is_empty(ty) || !integer::<M>(ty, symbols) {
            continue;
        }
        if !constant {
            return Some(ty);
        }
        fallback.get_or_insert(ty);
    }
    fallback
}

/// Arguments allow width promotion only for integer literals. Assignments
/// separately check whether a constant is exactly representable.
pub fn accepts_argument<M: Model>(
    actual: M::TypeIndex,
    target: M::TypeIndex,
    literal: bool,
    symbols: &(impl Facts<M> + ?Sized),
) -> bool {
    !M::is_empty(actual)
        && (type_check::<M>(target, false, actual, symbols)
            || (symbols.dispatch_pointer(target) && type_check::<M>(target, true, actual, symbols))
            || (literal
                && integer::<M>(actual, symbols)
                && integer::<M>(target, symbols)
                && symbols.get_type(target).size(symbols)
                    >= symbols.get_type(actual).size(symbols)))
}

pub fn changes_number<M: Model>(
    actual: M::TypeIndex,
    target: M::TypeIndex,
    symbols: &(impl Lookup<M> + ?Sized),
) -> bool {
    is_numeric::<M>(actual, symbols)
        && is_numeric::<M>(target, symbols)
        && symbols.get_type(actual).unqualified(symbols)
            != symbols.get_type(target).unqualified(symbols)
}

pub fn deferred_conversion<M: Model>(
    actual: M::TypeIndex,
    target: M::TypeIndex,
    symbols: &(impl Lookup<M> + ?Sized),
) -> bool {
    !type_check::<M>(target, true, actual, symbols) && !narrows_float::<M>(actual, target, symbols)
}

pub fn initialize_literal<M: Model>(
    literal: &str,
    literal_ty: M::TypeIndex,
    actual: M::TypeIndex,
    target: M::TypeIndex,
    symbols: &(impl Lookup<M> + ?Sized),
) -> Result<String, Error> {
    if integer::<M>(actual, symbols)
        && integer::<M>(target, symbols)
        && let Ok(value) = literal.parse::<i128>()
    {
        integer_range::<M>(value, target, symbols)?;
    }
    if narrows_float::<M>(actual, target, symbols) {
        return Err(Error::TypeMismatched);
    }
    normalize_scalar::<M>(literal, literal_ty, target, symbols).ok_or(Error::NumericConstantLoss)
}
pub fn integer_range<M: Model>(
    value: i128,
    target: M::TypeIndex,
    symbols: &(impl Lookup<M> + ?Sized),
) -> Result<(), Error> {
    let CompileType::Base(ty) = symbols.get_type(target).unqualified(symbols) else {
        unreachable!("integer target has a base type")
    };
    debug_assert_eq!(ty.data_type(), DataType::Integer);
    if integer_fits(value, ty) {
        Ok(())
    } else {
        Err(Error::IntegerConstantOutOfRange(value))
    }
}

pub enum Conversion {
    Identity,
    Numeric,
}

pub fn runtime_conversion<M: Model>(
    actual: M::TypeIndex,
    target: M::TypeIndex,
    symbols: &(impl Lookup<M> + ?Sized),
) -> Result<Conversion, Error> {
    if M::is_empty(actual) || !type_check::<M>(target, true, actual, symbols) {
        return Err(Error::TypeMismatched);
    }
    if actual != target && is_numeric::<M>(actual, symbols) && is_numeric::<M>(target, symbols) {
        Ok(Conversion::Numeric)
    } else {
        Ok(Conversion::Identity)
    }
}
