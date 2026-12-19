//! Read-only EIR traversal shared by analyses and optimizations.
use super::{Expr, ExprInst, ExprResult, Stmt};

impl ExprInst {
    pub fn visit_operands<'a>(&'a self, mut visit: impl FnMut(&'a ExprResult)) {
        self.find_operand(|operand| {
            visit(operand);
            None::<()>
        });
    }
}

pub fn visit_expressions(scope: &[Stmt], visit: &mut impl FnMut(Expr)) {
    walk(scope, &mut |_| {}, visit)
}

pub(crate) fn visit_statements(scope: &[Stmt], visit: &mut impl FnMut(&Stmt)) {
    walk(scope, visit, &mut |_| {})
}

// Structural order only. Branch-sensitive passes decide their own control flow.
fn walk(scope: &[Stmt], statement_hook: &mut impl FnMut(&Stmt), visit: &mut impl FnMut(Expr)) {
    for statement in scope {
        statement_hook(statement);
        match statement {
            Stmt::Initialize { initializer, .. } | Stmt::Declare { initializer, .. } => {
                visit(*initializer)
            }
            Stmt::Assign { left, right, .. } => {
                visit(*left);
                visit(*right);
            }
            Stmt::Evaluate(expr) | Stmt::Return(Some(expr)) => visit(*expr),
            Stmt::If {
                condition,
                then_branch,
                else_branch,
            } => {
                visit(*condition);
                walk(then_branch, statement_hook, visit);
                if let Some(branch) = else_branch {
                    walk(branch, statement_hook, visit);
                }
            }
            Stmt::While { condition, body } => {
                visit(*condition);
                walk(body, statement_hook, visit);
            }
            Stmt::For {
                init,
                condition,
                execution,
                body,
            } => {
                for part in [init, execution].into_iter().flatten() {
                    walk(std::slice::from_ref(part.as_ref()), statement_hook, visit);
                }
                visit(*condition);
                walk(body, statement_hook, visit);
            }
            Stmt::Match { value, branches } => {
                visit(*value);
                for (pattern, body) in branches {
                    if let Some(pattern) = pattern {
                        visit(*pattern);
                    }
                    walk(body, statement_hook, visit);
                }
            }
            Stmt::VariantMatch {
                value,
                branches,
                default,
                ..
            } => {
                visit(*value);
                for (_, _, body) in branches {
                    walk(body, statement_hook, visit);
                }
                if let Some(body) = default {
                    walk(body, statement_hook, visit);
                }
            }
            Stmt::ValueBlock { body, .. } | Stmt::Block(body) => walk(body, statement_hook, visit),
            Stmt::Return(None) | Stmt::Break | Stmt::Continue | Stmt::SourcePosition(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{
        FuncIndex, TypeIndex,
        linear::{Callee, LinearBody, TempId, VariableId},
    };

    #[test]
    fn indirect_pointer_is_an_operand_but_not_a_direct_edge() {
        let span = (1..4).into();
        let ptr = ExprResult::Global {
            id: VariableId {
                name: "callback".into(),
                ty: TypeIndex::empty(),
                declaration: span,
                constant: false,
            },
            span,
        };
        let arg = ExprResult::Value(TempId(1));
        let mut body = LinearBody::default();
        body.instructions.push(ExprInst::Call {
            callee: Callee::Indirect {
                pointer: ptr.clone(),
                signature: FuncIndex::empty(),
            },
            dst: TempId(2),
            result_type: None,
            args: vec![arg.clone()],
            pipeline: false,
            span,
        });
        let mut operands = vec![];
        body.instructions[0].visit_operands(|value| operands.push(value));
        assert_eq!(operands, [&ptr, &arg]);
        assert_eq!(body.mutable_global_span(), Some(span));
        assert_eq!(body.references().count(), 0);
        assert_eq!(body.calls().count(), 1);
    }

    #[test]
    fn nested_scopes_visit_every_expression_once() {
        let scope = [Stmt::For {
            init: Some(Box::new(Stmt::Evaluate(Expr(0)))),
            condition: Expr(1),
            execution: Some(Box::new(Stmt::Evaluate(Expr(2)))),
            body: vec![Stmt::Match {
                value: Expr(3),
                branches: vec![(Some(Expr(4)), vec![Stmt::Return(Some(Expr(5)))])],
            }],
        }];
        let mut seen = vec![];
        visit_expressions(&scope, &mut |expr| seen.push(expr.0));
        seen.sort();
        assert_eq!(seen, [0, 1, 2, 3, 4, 5]);
    }
}
