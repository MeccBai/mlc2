use super::*;
use crate::instruction::{Condition, Operator};

impl Expander<'_> {
    pub(super) fn runtime_failure(&mut self, code: &mut Vec<Instruction>, reason: &str) {
        let mut message = String::new();
        if let Some(source) = self.source {
            message.push_str(source.current_file().trim_start_matches(r"\\?\"));
            if let Some(position) = source.source_position(self.current_span) {
                message.push_str(&format!(":{}:{}", position.line, position.column));
            }
            message.push_str(": ");
        }
        message.push_str(if self.symbols.ctfe_worker {
            "CTFE error: "
        } else {
            "runtime error: "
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
        if !self.check_integer_overflow {
            code.push(instruction);
            return;
        }
        let ty = LlvmType::Int(bits);
        let overflow = self.allocate();
        match op {
            Operator::Add | Operator::Sub | Operator::Mul => {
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
                self.guard_overflow(code, overflow);
                return;
            }
            Operator::SDiv | Operator::SRem => {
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
                self.guard_overflow(code, overflow);
            }
            Operator::Shl | Operator::LShr | Operator::AShr => {
                code.push(Instruction::Compare {
                    target: overflow,
                    condition: Condition::UGe,
                    ty,
                    lhs: rhs.clone(),
                    rhs: IrValue::Integer(bits.into()),
                });
                self.guard_overflow(code, overflow);
            }
            _ => (),
        }
        code.push(instruction);
    }

    fn guard_overflow(&mut self, code: &mut Vec<Instruction>, flag: usize) {
        let failure = format!("overflow.{flag}");
        let success = format!("arithmetic.valid.{flag}");
        code.push(Instruction::ConditionalBranch {
            condition: IrValue::Reg(flag),
            then_label: failure.clone(),
            else_label: success.clone(),
        });
        code.push(Instruction::BasicBlock { label: failure });
        self.runtime_failure(code, "integer overflow");
        code.push(Instruction::BasicBlock { label: success });
    }
}
