//! Shared typed operands and infix evaluation order.
use crate::ast::{TypeIndex, symbols::Resolution, types::base_type::DataType};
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

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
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
