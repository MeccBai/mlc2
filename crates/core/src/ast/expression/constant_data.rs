use super::{Expression, InitialList};
use crate::ast::linear::ConstantData;
use crate::parser::out::Span;

impl Expression {
    pub(crate) fn from_constant_data(value: ConstantData, span: Span) -> Self {
        let initializer = match value {
            ConstantData::Scalar(literal) => return Expression::ConstValueE(literal, span),
            ConstantData::String(value) => InitialList::String { value },
            ConstantData::Array { ty, values } => InitialList::Array {
                ty,
                values: values
                    .into_iter()
                    .map(|value| Self::from_constant_data(value, span))
                    .collect(),
            },
            ConstantData::Unit { ty, values } => InitialList::List {
                onwer: Some(ty),
                values: values
                    .into_iter()
                    .map(|value| Self::from_constant_data(value, span))
                    .collect(),
            },
        };
        Expression::InitListE(initializer, span)
    }

    pub(crate) fn constant_data(&self) -> Option<ConstantData> {
        Some(match self {
            Expression::ConstValueE(literal, ..) => ConstantData::Scalar(literal.clone()),
            Expression::InitListE(InitialList::String { value }, ..) => {
                ConstantData::String(value.clone())
            }
            Expression::InitListE(InitialList::Array { ty, values }, ..) => ConstantData::Array {
                ty: *ty,
                values: values
                    .iter()
                    .map(Self::constant_data)
                    .collect::<Option<_>>()?,
            },
            Expression::InitListE(
                InitialList::List {
                    onwer: Some(ty),
                    values,
                },
                ..,
            ) => ConstantData::Unit {
                ty: *ty,
                values: values
                    .iter()
                    .map(Self::constant_data)
                    .collect::<Option<_>>()?,
            },
            _ => return None,
        })
    }
}
