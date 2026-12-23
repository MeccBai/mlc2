use super::*;
use crate::instruction::{Condition, FloatCondition};
use mlc_semantic::ast::linear::{ConstantData, ExprResult};

impl FunctionGenerator<'_> {
    pub(super) fn if_statement(
        &mut self,
        condition: Expr,
        then_branch: &[Stmt],
        else_branch: &[Stmt],
    ) {
        let yes = self.label("if.then");
        let no = self.label("if.else");
        let end = self.label("if.end");
        self.condition(condition, yes.clone(), no.clone());
        self.block(yes);
        let then_falls = self.scope(then_branch, end.clone());
        self.block(no);
        let else_falls = self.scope(else_branch, end.clone());
        if then_falls || else_falls {
            self.block(end);
        }
    }

    pub(super) fn while_statement(&mut self, predicate: Expr, statements: &[Stmt]) {
        let condition = self.label("while.condition");
        let body = self.label("while.body");
        let end = self.label("while.end");
        let mark = self.variables.position();
        self.branch(condition.clone());
        self.block(condition.clone());
        self.condition(predicate, body.clone(), end.clone());
        self.loops.push(LoopTarget {
            break_label: end.clone(),
            continue_label: condition.clone(),
            break_to: mark,
            continue_to: mark,
        });
        self.block(body);
        self.scope(statements, condition);
        self.loops.pop();
        self.block(end);
    }

    pub(super) fn for_statement(
        &mut self,
        init: Option<&Stmt>,
        predicate: Expr,
        execution: Option<&Stmt>,
        statements: &[Stmt],
    ) {
        let outer = self.variables.position();
        let debug_scope = self.begin_debug_scope(Some(self.expressions.span(predicate)));
        if let Some(init) = init {
            self.statements(std::slice::from_ref(init));
        }
        if self.terminated {
            fail("For initializer terminated its block");
        }
        let iteration = self.variables.position();
        let condition = self.label("for.condition");
        let body = self.label("for.body");
        let step = self.label("for.step");
        let exit = self.label("for.exit");
        let end = self.label("for.end");
        self.branch(condition.clone());
        self.block(condition.clone());
        self.condition(predicate, body.clone(), exit.clone());
        self.loops.push(LoopTarget {
            break_label: end.clone(),
            continue_label: step.clone(),
            break_to: outer,
            continue_to: iteration,
        });
        self.block(body);
        self.scope(statements, step.clone());
        self.block(step);
        if let Some(execution) = execution {
            self.statements(std::slice::from_ref(execution));
        }
        if !self.terminated {
            self.branch(condition);
        }
        self.loops.pop();
        self.block(exit);
        self.exit(ExitKind::Scope, outer, end.clone());
        let names: Vec<_> = self
            .variables
            .between(self.variables.position(), outer)
            .iter()
            .map(|v| v.name.clone())
            .collect();
        for name in names {
            self.bindings.remove(&name);
        }
        self.variables.restore(outer);
        self.end_debug_scope(debug_scope);
        self.block(end);
    }

    pub(super) fn match_statement(&mut self, value: Expr, branches: &[(Option<Expr>, Vec<Stmt>)]) {
        // Evaluate the scrutinee once. Pattern expressions are evaluated only along
        // the unmatched path; default is the fallback regardless of source position.
        let matched = self.expression(value);
        let operand = self.load(&matched);
        self.finish_temporaries();
        let end = self.label("match.end");
        let mut falls = false;
        let mut default = None;
        for (pattern, body) in branches {
            let Some(pattern) = pattern else {
                default = Some(body);
                continue;
            };
            let yes = self.label("match.arm");
            let no = self.label("match.next");
            let string_case = matches!(
                self.expressions.result(*pattern),
                ExprResult::ConstantData {
                    value: ConstantData::String(_),
                    ..
                }
            );
            let pattern = self.expression(*pattern);
            let rhs = self.load(&pattern);
            self.finish_temporaries();
            let target = self.allocate();
            let lhs = operand.clone();
            let ty = matched.ty.clone();
            self.code.push(match ty {
                LlvmType::Float | LlvmType::Double => Instruction::FloatCompare {
                    target,
                    condition: FloatCondition::OEq,
                    ty,
                    lhs,
                    rhs,
                },
                _ if string_case => Instruction::Call {
                    target: Some(target),
                    func: IrValue::Global(crate::memory::string_ops::STR_EQ.into()),
                    return_type: LlvmType::Int(1),
                    args: vec![
                        TypedValue {
                            ty: ty.clone(),
                            value: lhs,
                        },
                        TypedValue { ty, value: rhs },
                    ],
                    variadic_params: None,
                },
                _ => Instruction::Compare {
                    target,
                    condition: Condition::Eq,
                    ty,
                    lhs,
                    rhs,
                },
            });
            self.code.push(Instruction::ConditionalBranch {
                condition: IrValue::Reg(target),
                then_label: yes.clone(),
                else_label: no.clone(),
            });
            self.terminated = true;
            self.block(yes);
            falls |= self.scope(body, end.clone());
            self.block(no);
        }
        if let Some(body) = default {
            falls |= self.scope(body, end.clone());
        } else {
            self.code.push(Instruction::Unreachable);
            self.terminated = true;
        }
        if falls {
            self.block(end);
        }
    }
}
