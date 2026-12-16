//! Shared typed operands and infix evaluation order.
use crate::ast::{
    TypeIndex,
    symbols::Resolution,
    types::{CompileType, base_type::DataType},
};
use crate::diagnostic::ice::ice;
use crate::parser::out::TempLiteralKind;
use mlc_syntax::operators::Operator;

/// Evaluation order for a checked composite. Operand indices refer to its member list.
pub enum InfixStep<'a> {
    Operand(usize),
    BeforeRight(&'a Operator),
    Apply(&'a Operator),
}

pub(crate) fn infix_steps(operators: &[Operator]) -> Vec<InfixStep<'_>> {
    let mut steps = Vec::with_capacity(1 + operators.len() * 3);
    let mut pending: Vec<&Operator> = Vec::new();
    steps.push(InfixStep::Operand(0));
    for (index, op) in operators.iter().enumerate() {
        while pending
            .last()
            .is_some_and(|left| left.precedence() >= op.precedence())
        {
            steps.push(InfixStep::Apply(pending.pop().unwrap()));
        }
        steps.push(InfixStep::BeforeRight(op));
        steps.push(InfixStep::Operand(index + 1));
        pending.push(op);
    }
    steps.extend(pending.into_iter().rev().map(InfixStep::Apply));
    steps
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumValue {
    pub enum_type: TypeIndex,
    pub value: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConstValue {
    pub value: String,
    pub ty: TypeIndex,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Projection {
    pub owner: TypeIndex,
    pub ty: TypeIndex,
    pub through_ref: bool,
    pub writable: bool,
}

impl ConstValue {
    pub fn compare_numeric(
        &self,
        op: &Operator,
        other: &Self,
        left: &crate::ast::types::BaseType,
        right: &crate::ast::types::BaseType,
    ) -> Option<bool> {
        fn compare<T: PartialOrd>(op: &Operator, a: T, b: T) -> Option<bool> {
            use Operator::*;
            Some(match op {
                Equal => a == b,
                NotEqual => a != b,
                Less => a < b,
                LessOrEqual => a <= b,
                Greater => a > b,
                GreaterOrEqual => a >= b,
                _ => return None,
            })
        }
        fn widen(text: &str, ty: &crate::ast::types::BaseType) -> Option<f64> {
            match ty.data_type() {
                DataType::Integer => Some(text.parse::<i128>().ok()? as f64),
                DataType::Float if ty.bits() == 32 => text.parse::<f32>().ok().map(f64::from),
                DataType::Float => text.parse().ok(),
                DataType::Boolean => None,
            }
        }
        if left.data_type() == DataType::Integer && right.data_type() == DataType::Integer {
            return compare(
                op,
                self.value.parse::<i128>().ok()?,
                other.value.parse::<i128>().ok()?,
            );
        }
        compare(op, widen(&self.value, left)?, widen(&other.value, right)?)
    }

    pub fn null() -> Self {
        ConstValue {
            value: String::new(),
            ty: TypeIndex::empty(),
        }
    }

    pub fn new(value: (TempLiteralKind, String), symbols: &dyn Resolution) -> Self {
        let (kind, text) = value;

        let ty = match kind {
            TempLiteralKind::Integer => symbols.get_base(DataType::Integer, 32, true),
            TempLiteralKind::Float => symbols.get_base(DataType::Float, 64, true),
            TempLiteralKind::String => ice(
                "String literal type cannot be a base type, it must be a reference to a string type!",
            ),
            TempLiteralKind::Boolean => symbols.get_base(DataType::Boolean, 8, false),
            TempLiteralKind::Null => TypeIndex::empty(),
        };

        ConstValue { value: text, ty }
    }
}

pub(crate) fn operator_type(
    op: &Operator,
    operand: TypeIndex,
    symbols: &mut dyn Resolution,
) -> crate::infer::Inferred {
    use crate::infer::ValueCategory;
    let mut category = ValueCategory::Value;
    let ty = match op {
        Operator::EnumValue => match symbols.get_type(operand).unqualified() {
            CompileType::Enum(value) => value.underlying,
            _ => unreachable!("enum value requires an enum"),
        },
        Operator::BitPattern => {
            let CompileType::Base(base) = symbols.get_type(operand).unqualified() else {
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
            let CompileType::Ref(reference) = symbols.get_type(operand).unqualified() else {
                unreachable!("checked dereference requires a reference");
            };
            category = ValueCategory::Place {
                mutable: reference.mut_base,
            };
            operand.deref(symbols).expect("checked reference base")
        }
        _ => operand,
    };
    crate::infer::Inferred { ty, category }
}
