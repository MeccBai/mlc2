#[cfg(test)]
use super::{Expr, ExprInst, ExprResult, Stmt};
pub use mlc_elir::visitor::*;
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
        body.push_instruction(ExprInst::Call {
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
        body.instruction_stream()[0].visit_operands(|value| operands.push(value));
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
