use super::*;
use crate::ast::{
    expression::{Access, CompAtom, Composite, Expression, InitialList, UnaryExpr},
    symbols::Resolution,
    types::{CompileType, base_type::DataType},
};

mod call;
mod initializer;
mod projection;
mod types;

pub struct EirPlanner<'a> {
    symbols: &'a dyn Resolution,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EirError {
    pub span: Span,
}

impl std::fmt::Display for EirError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Checked expression at {:?} has no EIR lowering",
            self.span
        )
    }
}

impl std::error::Error for EirError {}

impl<'a> EirPlanner<'a> {
    pub fn new(symbols: &'a dyn Resolution) -> Self {
        Self { symbols }
    }

    pub fn operand(&self, expr: &Expression, target: Option<TypeIndex>) -> Option<OperandInput> {
        let span = expr.span();
        let source = match expr {
            Expression::Poison(..) => return None,
            Expression::InitListE(list, ..) => self.initializer(list, target, span)?,
            Expression::FuncCallE(call, ..) => self.call(call, target, span)?,
            Expression::CompositeE(composite, ..) => self.composite(composite, span)?,
            Expression::UnaryExprE(unary, ..) => self.unary(unary, span)?,
            Expression::VarValueE(variable, ..) => self.variable(variable, span),
            Expression::ConstValueE(..) => self.leaf(expr, target),
        };
        let transfer = self
            .expression_type(expr)
            .and_then(|ty| super::operands::transfer(&source, ty, target, self.symbols));
        Some(OperandInput {
            source,
            target,
            transfer,
        })
    }

    fn leaf(&self, expr: &Expression, target: Option<TypeIndex>) -> OperandSource {
        let expr = match target {
            Some(target) => expr.clone().normalize_initializer(target, self.symbols),
            None => expr.clone(),
        };
        let Expression::ConstValueE(literal, span) = expr else {
            unreachable!("checked scalar normalization produces a literal");
        };
        OperandSource::Result {
            value: ExprResult::Const { literal, span },
            span,
        }
    }

    fn variable(&self, variable: &std::rc::Rc<Variable>, span: Span) -> OperandSource {
        let id = variable.as_ref().into();
        let value = if self.symbols.local().owns_global(variable) {
            ExprResult::Global { id, span }
        } else {
            ExprResult::Variable { id, span }
        };
        OperandSource::Result { value, span }
    }

    fn atom(&self, atom: &CompAtom) -> Option<OperandSource> {
        let span = atom.span();
        Some(match atom {
            CompAtom::Poison(..) => return None,
            CompAtom::CompositeA(composite, ..) => self.composite(composite, span)?,
            CompAtom::FuncCallA(call, ..) => self.call(call, None, span)?,
            CompAtom::UnaryExprA(unary, ..) => self.unary(unary, span)?,
            CompAtom::VarValueA(variable, ..) => self.variable(variable, span),
            CompAtom::ConstValueA(literal, ..) => OperandSource::Result {
                value: ExprResult::Const {
                    literal: literal.clone(),
                    span,
                },
                span,
            },
        })
    }

    fn unary(&self, unary: &UnaryExpr, span: Span) -> Option<OperandSource> {
        Some(match unary {
            UnaryExpr::Access(access) => self.projection(access, span)?,
            UnaryExpr::Function { function, ty } => OperandSource::FunctionAddress {
                function: *function,
                ty: *ty,
                span,
            },
            UnaryExpr::Operator {
                op,
                value,
                inferred,
            } => {
                let input = Box::new(self.atom(value)?);
                if *op == Operator::Dereference {
                    OperandSource::Deref {
                        source: input,
                        pointee: inferred.ty,
                        writable: matches!(
                            inferred.category,
                            crate::infer::ValueCategory::Place { mutable: true }
                        ),
                        span,
                    }
                } else {
                    OperandSource::Unary {
                        op: op.clone(),
                        input,
                        ty: inferred.ty,
                        span,
                    }
                }
            }
        })
    }

    fn composite(&self, composite: &Composite, span: Span) -> Option<OperandSource> {
        if composite.members.is_empty() || composite.members.len() != composite.operators.len() + 1
        {
            return None;
        }
        let operands = composite
            .members
            .iter()
            .map(|atom| self.atom(atom))
            .collect::<Option<Vec<_>>>()?;
        Some(OperandSource::Composite {
            operands,
            operators: composite.operators.clone(),
            span,
        })
    }
}
