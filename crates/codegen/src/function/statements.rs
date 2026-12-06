use super::*;
use crate::ast::types::{CompileType, base_type::DataType};
use crate::instruction::Cast;

impl FunctionGenerator<'_> {
    pub(super) fn statements(&mut self, statements: &[Stmt]) {
        for statement in statements {
            if self.terminated {
                break;
            }
            self.statement(statement);
        }
    }

    fn statement(&mut self, statement: &Stmt) {
        match statement {
            Stmt::SourcePosition(span) => self.code.push(Instruction::Location {
                span: *span,
                step_into: true,
            }),
            Stmt::VariantMatch {
                value,
                owner,
                branches,
                default,
            } => {
                self.variant_match(*value, *owner, branches, default.as_deref());
            }
            Stmt::Declare {
                binding,
                initializer,
            } => {
                let (value, signed) = self.range_value(*initializer);
                let storage = self.storage(IrGenerator::type_lowering(binding.ty, self.package));
                self.store(&storage, value, signed);
                self.bind(binding.name.clone(), binding.ty, storage);
            }
            Stmt::Assign {
                left,
                right,
                target_type,
            } => {
                let target = self.expression(*left);
                let (value, signed) = self.range_value(*right);
                if target_type.has_res(self.package) {
                    self.drop_owned(*target_type, &target);
                }
                self.store(&target, value, signed);
            }
            Stmt::Evaluate(expression) => {
                self.expression(*expression);
            }
            Stmt::Return(value) => {
                if let Some(expression) = value {
                    let storage = self
                        .return_slot
                        .clone()
                        .expect("checked return value has storage");
                    let (value, signed) = self.range_value(*expression);
                    self.store(&storage, value, signed);
                }
                self.exit(
                    ExitKind::Return,
                    StackPosition::default(),
                    "function.return".into(),
                );
            }
            Stmt::Break | Stmt::Continue => {
                let target = self
                    .loops
                    .last()
                    .unwrap_or_else(|| fail("Loop exit without a loop"));
                let (kind, to, label) = if matches!(statement, Stmt::Break) {
                    (ExitKind::Break, target.break_to, target.break_label.clone())
                } else {
                    (
                        ExitKind::Continue,
                        target.continue_to,
                        target.continue_label.clone(),
                    )
                };
                self.exit(kind, to, label);
            }
            Stmt::Block(body) => self.anonymous_scope(body),
            Stmt::If {
                condition,
                then_branch,
                else_branch,
            } => self.if_statement(
                *condition,
                then_branch,
                else_branch.as_deref().unwrap_or(&[]),
            ),
            Stmt::While { condition, body } => self.while_statement(*condition, body),
            Stmt::For {
                init,
                condition,
                execution,
                body,
            } => self.for_statement(init.as_deref(), *condition, execution.as_deref(), body),
            Stmt::Match { value, branches } => self.match_statement(*value, branches),
        }
    }

    pub(super) fn anonymous_scope(&mut self, statements: &[Stmt]) {
        if statements.is_empty() {
            return;
        }
        let next = self.label("scope.end");
        if self.scope(statements, next.clone()) {
            self.block(next);
        }
    }

    pub(super) fn store(&mut self, storage: &LlvmValue, value: LlvmValue, signed: bool) {
        let operand = self.load(&value);
        let operand = if storage.ty != value.ty {
            let cast = match (&value.ty, &storage.ty) {
                (LlvmType::Int(from), LlvmType::Int(to)) if from > to => Cast::Trunc,
                (LlvmType::Int(_), LlvmType::Int(_)) if signed => Cast::SExt,
                (LlvmType::Int(_), LlvmType::Int(_)) => Cast::ZExt,
                (LlvmType::Float, LlvmType::Double) => Cast::FPExt,
                (LlvmType::Double, LlvmType::Float) => Cast::FPTrunc,
                (LlvmType::Int(_), LlvmType::Float | LlvmType::Double) if signed => Cast::SIToFP,
                (LlvmType::Int(_), LlvmType::Float | LlvmType::Double) => Cast::UIToFP,
                _ => fail("Unsupported checked storage conversion"),
            };
            let target = self.allocate();
            self.code.push(Instruction::Cast {
                target,
                op: cast,
                value: TypedValue {
                    ty: value.ty,
                    value: operand,
                },
                to: storage.ty.clone(),
            });
            IrValue::Reg(target)
        } else {
            operand
        };
        self.code.push(Instruction::Store {
            pointer: IrValue::Reg(storage.reg.unwrap()),
            value: TypedValue {
                ty: storage.ty.clone(),
                value: operand,
            },
            align: None,
        });
    }

    pub(super) fn condition(&mut self, expression: Expr, then_label: String, else_label: String) {
        let value = self.expression(expression);
        let condition = self.load(&value);
        self.code.push(Instruction::ConditionalBranch {
            condition,
            then_label,
            else_label,
        });
        self.terminated = true;
    }
}
