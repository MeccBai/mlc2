use super::*;
use crate::instruction::Condition;

impl Expander<'_> {
    pub(super) fn str_operation(
        &mut self,
        op: mlc_core::ast::linear::Intrinsic,
        args: impl Iterator<Item = Lowered>,
    ) -> Lowered {
        use crate::memory::string_ops::{STR_AT, STR_EQ, STR_VIEW};
        use mlc_core::ast::linear::Intrinsic;
        let (name, ty) = match op {
            Intrinsic::StrEq => (STR_EQ, LlvmType::Int(1)),
            Intrinsic::StrAt => (STR_AT, LlvmType::Int(8)),
            Intrinsic::StrView => (
                STR_VIEW,
                LlvmType::Struct(vec![LlvmType::Ptr, LlvmType::Int(64)]),
            ),
            _ => unreachable!(),
        };
        let mut code = Vec::new();
        let args = args
            .map(|mut arg| {
                let value = self.load(&mut arg.value);
                code.extend(arg.value.code);
                TypedValue {
                    ty: arg.value.ty,
                    value,
                }
            })
            .collect();
        let target = self.allocate();
        code.push(Instruction::Call {
            target: Some(target),
            func: IrValue::Global(name.into()),
            return_type: ty.clone(),
            args,
            variadic_params: None,
        });
        Lowered {
            signed: false,
            value: LlvmValue {
                code,
                ty,
                reg: Some(target),
                in_reg: true,
            },
        }
    }

    pub(super) fn ctfe_output(&mut self, kind: Builtin, mut text: LlvmValue) -> Lowered {
        if self.symbols.ctfe_worker {
            let operand = self.load(&mut text);
            let aggregate = TypedValue {
                ty: text.ty.clone(),
                value: operand,
            };
            let pointer = self.allocate();
            let length = self.allocate();
            text.code.extend([
                Instruction::ExtractValue {
                    target: pointer,
                    aggregate: aggregate.clone(),
                    index: 0,
                },
                Instruction::ExtractValue {
                    target: length,
                    aggregate,
                    index: 1,
                },
                Instruction::Call {
                    target: None,
                    func: IrValue::Global("__mlc_ctfe_output".into()),
                    return_type: LlvmType::Void,
                    args: vec![
                        TypedValue {
                            ty: LlvmType::Ptr,
                            value: IrValue::Reg(pointer),
                        },
                        TypedValue {
                            ty: LlvmType::Int(64),
                            value: IrValue::Reg(length),
                        },
                        TypedValue {
                            ty: LlvmType::Int(32),
                            value: IrValue::Integer(match kind {
                                Builtin::CtfePrint => 0,
                                Builtin::CtfePrintln => 1,
                                Builtin::CtfeError => 2,
                                _ => unreachable!(),
                            }),
                        },
                    ],
                    variadic_params: None,
                },
            ]);
        }
        return Lowered {
            signed: false,
            value: LlvmValue {
                code: text.code,
                ty: LlvmType::Void,
                reg: None,
                in_reg: true,
            },
        };
    }

    pub(super) fn str_from_parts(
        &mut self,
        mut pointer: LlvmValue,
        mut length: LlvmValue,
        signed: bool,
    ) -> Lowered {
        let pointer_operand = self.load(&mut pointer);
        let length_operand = self.load(&mut length);
        let length_operand =
            self.convert_initializer(&mut length, length_operand, &LlvmType::Int(64), signed);
        let mut code = pointer.code;
        code.extend(length.code);
        let ty = LlvmType::Struct(vec![LlvmType::Ptr, LlvmType::Int(64)]);
        let aggregate = self.allocate();
        let result = self.allocate();
        code.push(Instruction::InsertValue {
            target: aggregate,
            aggregate: TypedValue {
                ty: ty.clone(),
                value: IrValue::ZeroInitializer,
            },
            value: TypedValue {
                ty: LlvmType::Ptr,
                value: pointer_operand,
            },
            index: 0,
        });
        code.push(Instruction::InsertValue {
            target: result,
            aggregate: TypedValue {
                ty: ty.clone(),
                value: IrValue::Reg(aggregate),
            },
            value: TypedValue {
                ty: LlvmType::Int(64),
                value: length_operand,
            },
            index: 1,
        });
        return Lowered {
            signed: false,
            value: LlvmValue {
                code,
                ty,
                reg: Some(result),
                in_reg: true,
            },
        };
    }

    pub(super) fn str_field(&mut self, kind: Builtin, mut value: LlvmValue) -> Lowered {
        let operand = self.load(&mut value);
        let target = self.allocate();
        value.code.push(Instruction::ExtractValue {
            target,
            aggregate: TypedValue {
                ty: value.ty.clone(),
                value: operand,
            },
            index: usize::from(kind == Builtin::StrLen),
        });
        return Lowered {
            signed: false,
            value: LlvmValue {
                code: value.code,
                ty: if kind == Builtin::StrLen {
                    LlvmType::Int(64)
                } else {
                    LlvmType::Ptr
                },
                reg: Some(target),
                in_reg: true,
            },
        };
    }

    pub(super) fn str_first_byte(&mut self, mut value: LlvmValue) -> Lowered {
        let operand = self.load(&mut value);
        let aggregate = TypedValue {
            ty: value.ty,
            value: operand,
        };
        let length = self.allocate();
        let has_byte = self.allocate();
        let pointer = self.allocate();
        let byte = self.allocate();
        let result = self.allocate();
        let nonempty = format!("first_byte.{result}.nonempty");
        let empty = format!("first_byte.{result}.empty");
        let end = format!("first_byte.{result}.end");
        let ty = LlvmType::Int(8);
        value.code.extend([
            Instruction::ExtractValue {
                target: length,
                aggregate: aggregate.clone(),
                index: 1,
            },
            Instruction::Compare {
                target: has_byte,
                condition: Condition::Ne,
                ty: LlvmType::Int(64),
                lhs: IrValue::Reg(length),
                rhs: IrValue::Integer(0),
            },
            Instruction::ConditionalBranch {
                condition: IrValue::Reg(has_byte),
                then_label: nonempty.clone(),
                else_label: empty.clone(),
            },
            Instruction::BasicBlock {
                label: nonempty.clone(),
            },
            Instruction::ExtractValue {
                target: pointer,
                aggregate,
                index: 0,
            },
            Instruction::Load {
                target: byte,
                ty: ty.clone(),
                pointer: IrValue::Reg(pointer),
                align: None,
            },
            Instruction::Branch { label: end.clone() },
            Instruction::BasicBlock {
                label: empty.clone(),
            },
            Instruction::Branch { label: end.clone() },
            Instruction::BasicBlock { label: end },
            Instruction::Phi {
                target: result,
                ty: ty.clone(),
                incoming: vec![(IrValue::Reg(byte), nonempty), (IrValue::Integer(0), empty)],
            },
        ]);
        Lowered {
            value: LlvmValue {
                code: value.code,
                ty,
                reg: Some(result),
                in_reg: true,
            },
            signed: false,
        }
    }
}
