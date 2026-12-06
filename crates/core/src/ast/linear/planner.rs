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

    pub fn globals(
        &self,
        variables: impl IntoIterator<Item = &'a std::rc::Rc<Variable>>,
    ) -> Result<GlobalInitializers, EirError> {
        let mut body = LinearBody::default();
        let mut initializers = Vec::new();
        for variable in variables {
            let span = variable.declaration_span;
            let target = body.append_operand(OperandInput {
                source: OperandSource::Result {
                    value: ExprResult::Global {
                        id: variable.as_ref().into(),
                        span,
                    },
                    span,
                },
                target: None,
                transfer: None,
            });
            let input = self
                .operand(&variable.init_val, Some(variable.var_type))
                .ok_or(EirError {
                    span: variable.init_val.span(),
                })?;
            initializers.push((target, body.append_operand(input)));
        }
        Ok(GlobalInitializers {
            body,
            assignments: initializers,
        })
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
        let transfer = if matches!(source, OperandSource::Todo { .. }) {
            None
        } else {
            target.and_then(|target| self.transfer(expr, target))
        };
        Some(OperandInput {
            source,
            target,
            transfer,
        })
    }

    fn transfer(&self, expr: &Expression, target: TypeIndex) -> Option<Transfer> {
        let source = self.expression_type(expr).filter(|ty| !ty.is_empty())?;
        if target.has_res(self.symbols)
            && source.has_res(self.symbols)
            && matches!(
                expr,
                Expression::VarValueE(..)
                    | Expression::UnaryExprE(
                        UnaryExpr::Access(_)
                            | UnaryExpr::Operator {
                                op: Operator::Dereference,
                                ..
                            },
                        ..
                    )
            )
        {
            return Some(Transfer::Move { ty: source });
        }
        match (
            self.symbols.get_type(target).unqualified(),
            self.symbols.get_type(source).unqualified(),
        ) {
            (CompileType::Ref(destination), CompileType::Ref(source))
                if !destination.ownership && source.ownership =>
            {
                Some(Transfer::RefCopy {
                    ty: target,
                    mutable: destination.mut_base,
                })
            }
            _ => None,
        }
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
