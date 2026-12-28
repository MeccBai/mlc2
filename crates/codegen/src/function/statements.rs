use super::*;
use crate::ast::types::{CompileType, base_type::DataType};
use crate::instruction::Cast;
use mlc_semantic::ast::ops::*;

impl FunctionGenerator<'_> {
    pub(super) fn statements(&mut self, statements: &[Stmt]) {
        for statement in statements {
            if self.terminated {
                break;
            }
            self.statement(statement);
            self.finish_temporaries();
        }
    }

    fn statement(&mut self, statement: &Stmt) {
        match statement {
            Stmt::SourcePosition(span) => self.code.push(Instruction::Location {
                span: *span,
                step_into: true,
            }),
            Stmt::VariantMatch {
                owned,
                value,
                owner,
                branches,
                default,
            } => {
                self.variant_match(*value, *owner, *owned, branches, default.as_deref());
            }
            Stmt::ValueBlock { binding, body } => {
                let storage = self.storage_aligned(
                    IrGenerator::type_lowering(binding.ty, self.package),
                    Some(binding.ty.align(self.package)),
                );
                // Expose the destination to initializers, but register cleanup only at the join.
                self.bindings.insert(binding.name.clone(), storage.clone());
                self.statements(body);
                self.bindings.remove(&binding.name);
                if !self.terminated {
                    self.bind(binding.name.clone(), binding.ty, storage);
                }
            }
            Stmt::Initialize {
                binding,
                initializer,
            } => {
                let storage = self.bindings[&binding.name].clone();
                self.store_range(*initializer, &storage, true);
            }
            Stmt::Declare {
                binding,
                initializer,
            } => {
                let storage = self.storage_aligned(
                    IrGenerator::type_lowering(binding.ty, self.package),
                    Some(binding.ty.align(self.package)),
                );
                self.store_range(*initializer, &storage, true);
                self.debug_variable(binding, &storage, None);
                self.bind(binding.name.clone(), binding.ty, storage);
            }
            Stmt::Assign {
                left,
                right,
                target_type,
            } => {
                let target = self.expression(*left);
                if target_type.has_res(self.package) {
                    let (value, signed) = self.range_value(*right);
                    self.drop_owned(*target_type, &target);
                    self.store(&target, value, signed);
                } else {
                    self.store_range(*right, &target, false);
                }
            }
            Stmt::Evaluate(expression) => {
                // An aggregate literal owns its slot. A projected place belongs
                // to its base and must never be dropped independently.
                use mlc_semantic::ast::linear::{ExprInst, ExprResult};
                let owner = match self.expressions.result(*expression) {
                    ExprResult::TypedValue(result) => Some(result.ty),
                    ExprResult::TypedPlace(_) => self
                        .expressions
                        .instructions(*expression)
                        .last()
                        .and_then(ExprInst::aggregate_owner),
                    _ => None,
                };
                if let Some(ty) = owner.filter(|ty| ty.has_res(self.package)) {
                    let slot = self.storage_aligned(
                        IrGenerator::type_lowering(ty, self.package),
                        Some(ty.align(self.package)),
                    );
                    self.store_range(*expression, &slot, true);
                    self.drop_owned(ty, &slot);
                } else {
                    self.expression(*expression);
                }
            }
            Stmt::Return(value) => {
                if let Some(expression) = value {
                    let storage = self
                        .return_slot
                        .clone()
                        .expect("checked return value has storage");
                    self.store_range(*expression, &storage, false);
                }
                self.finish_temporaries();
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

    pub(super) fn store_range(&mut self, expr: Expr, storage: &LlvmValue, fresh: bool) {
        let destination = Destination {
            slot: storage,
            fresh,
        };
        let (value, signed) = self.range_value_into(expr, Some(destination));
        if !destination.contains(&value) {
            self.store(storage, value, signed);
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
        self.finish_temporaries();
        self.code.push(Instruction::ConditionalBranch {
            condition,
            then_label,
            else_label,
        });
        self.terminated = true;
    }
}
