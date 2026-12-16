use super::*;
use crate::instruction::{Condition, Operator};

impl Expander<'_> {
    pub(super) fn runtime_failure(&mut self, code: &mut Vec<Instruction>, reason: &str) {
        let mut message = String::new();
        if self.symbols.ctfe_worker && let Some(source) = self.source {
            message.push_str(source.current_file().trim_start_matches(r"\\?\"));
            if let Some(position) = source.source_position(self.current_span) {
                message.push_str(&format!(":{}:{}", position.line, position.column));
            }
            message.push_str(": ");
        }
        message.push_str(if self.symbols.ctfe_worker {
            "CTFE error: [Safe] "
        } else {
            "[Safe] "
        });
        message.push_str(reason);
        message.push('\n');
        let bytes = message.into_bytes();
        let name = self.strings.name(&bytes);
        let length = bytes.len();
        code.push(Instruction::StringConstant {
            name: name.clone(),
            bytes,
        });
        code.push(Instruction::Call {
            target: None,
            func: IrValue::Global("__mlc_write_stderr".into()),
            return_type: LlvmType::Void,
            args: vec![
                TypedValue {
                    ty: LlvmType::Ptr,
                    value: IrValue::Global(name),
                },
                TypedValue {
                    ty: LlvmType::Int(64),
                    value: IrValue::Integer(length as i128),
                },
            ],
            variadic_params: None,
        });
        // A trap can leave the worker waiting for the OS crash reporter past MaxTime.
        let (termination, args) = if self.symbols.ctfe_worker {
            (
                "exit",
                vec![TypedValue {
                    ty: LlvmType::Int(32),
                    value: IrValue::Integer(1),
                }],
            )
        } else {
            (crate::memory::TRAP, vec![])
        };
        code.push(Instruction::Call {
            target: None,
            func: IrValue::Global(termination.into()),
            return_type: LlvmType::Void,
            args,
            variadic_params: None,
        });
        code.push(Instruction::Unreachable);
    }

    pub(super) fn emit_arithmetic(
        &mut self,
        code: &mut Vec<Instruction>,
        instruction: Instruction,
        signed: bool,
    ) {
        let Instruction::Operation {
            target,
            op,
            ty: LlvmType::Int(bits),
            ref lhs,
            ref rhs,
        } = instruction
        else {
            code.push(instruction);
            return;
        };
        let division = matches!(op, Operator::SDiv | Operator::UDiv | Operator::SRem | Operator::URem);
        if !self.symbols.ctfe_worker && !(self.guard_divide && division) {
            code.push(instruction);
            return;
        }
        let ty = LlvmType::Int(bits);
        if division && !matches!(rhs, IrValue::Integer(n) if *n != 0) {
            let zero = self.allocate();
            code.push(Instruction::Compare {
                target: zero,
                condition: Condition::Eq,
                ty: ty.clone(),
                lhs: rhs.clone(),
                rhs: IrValue::Integer(0),
            });
            self.guard_arithmetic(code, zero, "division by zero");
        }
        match op {
            Operator::Add | Operator::Sub | Operator::Mul => {
                let overflow = self.allocate();
                let operation = match op {
                    Operator::Add => "add",
                    Operator::Sub => "sub",
                    _ => "mul",
                };
                let sign = if signed { "s" } else { "u" };
                let pair = self.allocate();
                let result = LlvmType::Struct(vec![ty.clone(), LlvmType::Int(1)]);
                code.push(Instruction::Call {
                    target: Some(pair),
                    func: IrValue::Global(format!("llvm.{sign}{operation}.with.overflow.i{bits}")),
                    return_type: result.clone(),
                    args: [lhs, rhs]
                        .map(|v| TypedValue {
                            ty: ty.clone(),
                            value: v.clone(),
                        })
                        .into(),
                    variadic_params: None,
                });
                for (index, dst) in [target, overflow].into_iter().enumerate() {
                    code.push(Instruction::ExtractValue {
                        target: dst,
                        aggregate: TypedValue {
                            ty: result.clone(),
                            value: IrValue::Reg(pair),
                        },
                        index,
                    });
                }
                self.guard_arithmetic(code, overflow, "integer overflow");
                return;
            }
            Operator::SDiv | Operator::SRem if !matches!(rhs, IrValue::Integer(n) if *n != -1) => {
                let overflow = self.allocate();
                // LLVM requires the guard before evaluating MIN / -1 or MIN % -1.
                let min = self.allocate();
                let negative_one = self.allocate();
                for (target, value, bound) in
                    [(min, lhs, -(1i128 << (bits - 1))), (negative_one, rhs, -1)]
                {
                    code.push(Instruction::Compare {
                        target,
                        condition: Condition::Eq,
                        ty: ty.clone(),
                        lhs: value.clone(),
                        rhs: IrValue::Integer(bound),
                    });
                }
                code.push(Instruction::Operation {
                    target: overflow,
                    op: Operator::And,
                    ty: LlvmType::Int(1),
                    lhs: IrValue::Reg(min),
                    rhs: IrValue::Reg(negative_one),
                });
                let reason = match op {
                    Operator::SDiv => "signed division overflow (MIN / -1)",
                    _ => "signed remainder overflow (MIN % -1)",
                };
                self.guard_arithmetic(code, overflow, reason);
            }
            Operator::Shl | Operator::LShr | Operator::AShr => {
                let overflow = self.allocate();
                code.push(Instruction::Compare {
                    target: overflow,
                    condition: Condition::UGe,
                    ty,
                    lhs: rhs.clone(),
                    rhs: IrValue::Integer(bits.into()),
                });
                self.guard_arithmetic(code, overflow, "integer overflow");
            }
            _ => (),
        }
        code.push(instruction);
    }

    fn guard_arithmetic(&mut self, code: &mut Vec<Instruction>, flag: usize, reason: &str) {
        let failure = format!("overflow.{flag}");
        let success = format!("arithmetic.valid.{flag}");
        code.push(Instruction::ConditionalBranch {
            condition: IrValue::Reg(flag),
            then_label: failure.clone(),
            else_label: success.clone(),
        });
        code.push(Instruction::BasicBlock { label: failure });
        self.runtime_failure(code, reason);
        code.push(Instruction::BasicBlock { label: success });
    }
}
