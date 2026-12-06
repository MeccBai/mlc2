//! Check constant conversions before LLVM can silently narrow an integer.
use crate::ast::expression::{Expression, InitialList, UnaryExpr, operators::Operator};
use crate::ast::{
    TypeIndex,
    config::Config,
    symbols::Resolution,
    types::{CompileType, base_type::DataType},
};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::Span;

use super::TypeInfer;
use std::ops::Deref;
impl<'a, S> TypeInfer<'a, S>
where
    S: Deref<Target = dyn Resolution + 'a>,
{
    pub fn check_constant_range(&mut self, expression: &Expression, target: TypeIndex, span: Span) {
        let config = &mut *self.config;
        let symbols: &dyn Resolution = &*self.symbols;
        if target.is_empty() || config.is_poisoned() {
            return;
        }
        let folded = expression.clone().const_fold(config, symbols);
        match (symbols.get_type(target).unqualified(), &folded) {
            (CompileType::Base(ty), _) if ty.data_type() == DataType::Integer => {
                let value = match &folded {
                    Expression::ConstValueE(value, ..) => value.value.parse::<i128>().ok(),
                    Expression::UnaryExprE(
                        UnaryExpr::Operator {
                            op: Operator::Negate,
                            value,
                            ..
                        },
                        ..,
                    ) => match value.as_ref() {
                        crate::ast::expression::CompAtom::ConstValueA(value, ..) => {
                            value.value.parse::<i128>().ok().and_then(i128::checked_neg)
                        }
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(value) = value {
                    super::constant_value::check_integer_range(
                        value, target, config, symbols, span,
                    );
                }
            }
            (
                CompileType::List(list),
                Expression::InitListE(InitialList::Array { values, .. }, ..),
            ) => {
                for value in values {
                    value.check_constant_range(list.element_type, config, symbols, span);
                }
            }
            (
                CompileType::Unit(unit),
                Expression::InitListE(InitialList::List { values, .. }, ..),
            ) => {
                for (value, member) in values.iter().zip(&unit.members) {
                    value.check_constant_range(member.member_type, config, symbols, span);
                }
            }
            _ => {}
        }
        if !config.is_poisoned() && folded.numeric_constant_loss(target, symbols) {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::NumericConstantLoss {
                    target: target.format(symbols),
                }),
                span,
            );
        }
    }
}
