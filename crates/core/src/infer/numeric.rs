//! Value-aware scalar initialization. Runtime conversions must preserve the full domain.
use crate::ast::expression::{CompAtom, ConstValue, Expression, UnaryExpr, operators::Operator};
use crate::ast::{
    TypeIndex,
    config::Config,
    symbols::Resolution,
    types::{
        CompileType,
        base_type::{BaseType, DataType},
    },
};

enum Number {
    Integer(i128),
    Float(f64),
}

use super::TypeInfer;
impl TypeInfer<'_> {
    pub(crate) fn numeric_compatible_with_type(
        &self,
        expression: &Expression,
        source: TypeIndex,
        target: TypeIndex,
    ) -> Option<bool> {
        let symbols = &*self.symbols;
        if target.is_empty() || source.is_empty() {
            return None;
        }
        let (CompileType::Base(to), CompileType::Base(from)) = (
            symbols.get_type(target).unqualified(),
            symbols.get_type(source).unqualified(),
        ) else {
            return None;
        };
        if !numeric(to) || !numeric(from) {
            return None;
        }
        // Floating-point narrowing requires an explicit cast, even for exact constants.
        if float_narrows(from, to) {
            return Some(false);
        }
        Some(match number(expression, symbols) {
            Some(value) => representable(&value, to),
            None => to.type_check(true, from),
        })
    }
    pub(crate) fn numeric_loss(
        expression: &Expression,
        target: TypeIndex,
        symbols: &dyn Resolution,
    ) -> bool {
        let CompileType::Base(to) = symbols.get_type(target).unqualified() else {
            return false;
        };
        numeric(to) && number(expression, symbols).is_some_and(|value| !representable(&value, to))
    }
    pub fn normalize_value(
        expression: Expression,
        target: TypeIndex,
        symbols: &(impl crate::ast::types::TypeLookup + ?Sized),
    ) -> Expression {
        let span = expression.span();
        if let Some(value) =
            number(&expression, symbols).and_then(|value| normalize_number(value, target, symbols))
        {
            return Expression::ConstValueE(value, span);
        }
        match (expression, symbols.get_type(target).unqualified()) {
            (
                Expression::InitListE(
                    crate::ast::expression::InitialList::Array { ty, values },
                    ..,
                ),
                CompileType::List(list),
            ) => Expression::InitListE(
                crate::ast::expression::InitialList::Array {
                    ty,
                    values: values
                        .into_iter()
                        .map(|value| value.normalize_initializer(list.element_type, symbols))
                        .collect(),
                },
                span,
            ),
            (
                Expression::InitListE(
                    crate::ast::expression::InitialList::List { onwer, values },
                    ..,
                ),
                CompileType::Unit(unit),
            ) => Expression::InitListE(
                crate::ast::expression::InitialList::List {
                    onwer,
                    values: values
                        .into_iter()
                        .zip(&unit.members)
                        .map(|(value, member)| {
                            value.normalize_initializer(member.member_type, symbols)
                        })
                        .collect(),
                },
                span,
            ),
            (value, _) => value,
        }
    }
}
fn float_narrows(from: &BaseType, to: &BaseType) -> bool {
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

fn number(
    expression: &Expression,
    symbols: &(impl crate::ast::types::TypeLookup + ?Sized),
) -> Option<Number> {
    match expression {
        Expression::ConstValueE(value, ..) => scalar_number(value, symbols),
        Expression::UnaryExprE(
            UnaryExpr::Operator {
                op: Operator::Negate,
                value,
                ..
            },
            ..,
        ) => {
            let CompAtom::ConstValueA(value, ..) = value.as_ref() else {
                return None;
            };
            match number(
                &Expression::ConstValueE(value.clone(), expression.span()),
                symbols,
            )? {
                Number::Integer(value) => value.checked_neg().map(Number::Integer),
                Number::Float(value) => Some(Number::Float(-value)),
            }
        }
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
