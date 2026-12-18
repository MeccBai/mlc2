use super::*;
use crate::instruction::Condition;

impl Expander<'_> {
    pub(super) fn emit_create(
        &mut self,
        element: TypeIndex,
        aggregate: Option<bool>,
        args: impl Iterator<Item = Lowered>,
    ) -> Lowered {
        let mut code = Vec::new();
        let mut inputs = args
            .map(|mut arg| {
                let value = self.load(&mut arg.value);
                code.append(&mut arg.value.code);
                TypedValue {
                    ty: arg.value.ty,
                    value,
                }
            })
            .collect::<Vec<_>>();
        let bits =
            (mlc_core::ast::types::TypeLookup::target_layout(self.symbols).ptr_size * 8) as u32;
        let mut one = self.emit_wide_integer(1, bits);
        code.append(&mut one.value.code);
        one.value.code = code;
        let mut result = self.emit_alloc(element, false, true, one);
        if let Some(structure) = aggregate {
            let slot = LlvmValue {
                code: vec![],
                ty: IrGenerator::type_lowering(element, self.symbols),
                reg: result.value.reg,
                in_reg: false,
            };
            let fields = inputs.into_iter().map(|v| (Vec::new(), v)).collect();
            let initialized = self.emit_aggregate(
                element,
                structure,
                fields,
                Some(Destination {
                    slot: &slot,
                    fresh: true,
                }),
            );
            result.value.code.extend(initialized.value.code);
        } else {
            result.value.code.push(Instruction::Store {
                pointer: IrValue::Reg(result.value.reg.unwrap()),
                value: inputs.pop().unwrap(),
                align: None,
            });
        }
        result
    }

    pub(super) fn emit_dealloc(
        &mut self,
        resource: TypeIndex,
        raw: bool,
        mut value: LlvmValue,
    ) -> Lowered {
        if raw {
            // Restore the single-element owner so the normal recursive drop path runs.
            let pointer = self.load(&mut value);
            let bits =
                (mlc_core::ast::types::TypeLookup::target_layout(self.symbols).ptr_size * 8) as u32;
            value = self
                .pack_resource(value.code, bits, pointer, IrValue::Integer(1))
                .value;
        }
        let IrValue::Reg(slot) = self.address(&mut value) else {
            unreachable!()
        };
        IrGenerator::append_drop(
            resource,
            slot,
            &mut self.next,
            &mut value.code,
            self.symbols,
        );
        return Lowered {
            signed: false,
            value: LlvmValue {
                code: value.code,
                ty: LlvmType::Void,
                reg: None,
                in_reg: true,
            },
        };
    }

    pub(super) fn emit_alloc(
        &mut self,
        element: TypeIndex,
        null_init: bool,
        raw: bool,
        mut input: Lowered,
    ) -> Lowered {
        let operand = self.load(&mut input.value);
        let size = element.layout(self.symbols.arenas()).stride();
        let bits =
            (mlc_core::ast::types::TypeLookup::target_layout(self.symbols).ptr_size * 8) as u32;
        let maximum = (1u128 << bits) - 1;
        let (count, overflow) = self.allocation_count(&mut input, operand, bits, maximum);
        // Invalid sizes and allocation failures terminate without unwinding.
        let checked = self.allocate();
        let bytes = self.allocate();
        let result = self.allocate();
        let nonnull = self.allocate();
        let success = format!("alloc.{result}.success");
        let failure = format!("alloc.{result}.failure");
        let end = format!("alloc.{result}.end");
        input.value.code.push(Instruction::Compare {
            target: checked,
            condition: Condition::ULe,
            ty: LlvmType::Int(bits),
            lhs: count.clone(),
            rhs: IrValue::Integer((maximum / size.max(1) as u128) as i128),
        });
        let condition = if input.signed {
            let nonnegative = self.allocate();
            let valid = self.allocate();
            input.value.code.extend([
                Instruction::Compare {
                    target: nonnegative,
                    condition: Condition::SGe,
                    ty: LlvmType::Int(bits),
                    lhs: count.clone(),
                    rhs: IrValue::Integer(0),
                },
                Instruction::Operation {
                    target: valid,
                    op: Operator::And,
                    ty: LlvmType::Int(1),
                    lhs: IrValue::Reg(checked),
                    rhs: IrValue::Reg(nonnegative),
                },
            ]);
            IrValue::Reg(valid)
        } else {
            IrValue::Reg(checked)
        };
        let condition = if let Some(overflow) = overflow {
            let valid = self.allocate();
            input.value.code.push(Instruction::Operation {
                target: valid,
                op: Operator::And,
                ty: LlvmType::Int(1),
                lhs: condition,
                rhs: IrValue::Reg(overflow),
            });
            IrValue::Reg(valid)
        } else {
            condition
        };
        input.value.code.extend([
            Instruction::ConditionalBranch {
                condition,
                then_label: success.clone(),
                else_label: failure.clone(),
            },
            Instruction::BasicBlock {
                label: success.clone(),
            },
            Instruction::Operation {
                target: bytes,
                op: Operator::Mul,
                ty: LlvmType::Int(bits),
                lhs: count.clone(),
                rhs: IrValue::Integer(size as i128),
            },
            Instruction::Call {
                target: Some(result),
                func: IrValue::Global(if null_init { "calloc" } else { "malloc" }.into()),
                return_type: LlvmType::Ptr,
                args: [TypedValue {
                    ty: LlvmType::Int(bits),
                    value: IrValue::Reg(bytes),
                }]
                .into_iter()
                .chain(null_init.then_some(TypedValue {
                    ty: LlvmType::Int(bits),
                    value: IrValue::Integer(1),
                }))
                .collect(),
                variadic_params: None,
            },
            Instruction::Compare {
                target: nonnull,
                condition: Condition::Ne,
                ty: LlvmType::Ptr,
                lhs: IrValue::Reg(result),
                rhs: IrValue::Null,
            },
            Instruction::ConditionalBranch {
                condition: IrValue::Reg(nonnull),
                then_label: end.clone(),
                else_label: failure.clone(),
            },
            Instruction::BasicBlock {
                label: failure.clone(),
            },
            Instruction::Call {
                target: None,
                func: IrValue::Global("abort".into()),
                return_type: LlvmType::Void,
                args: vec![],
                variadic_params: None,
            },
            Instruction::Unreachable,
            Instruction::BasicBlock { label: end },
        ]);
        if null_init && let Some(value) = IrGenerator::nonzero_null(element, self.symbols) {
            let ty = IrGenerator::type_lowering(element, self.symbols);
            IrGenerator::for_elements(
                element,
                result,
                count.clone(),
                &mut self.next,
                &mut input.value.code,
                self.symbols,
                |item, _, code| {
                    code.push(Instruction::Store {
                        pointer: IrValue::Reg(item),
                        value: TypedValue { ty, value },
                        align: None,
                    });
                },
            );
        }
        if raw {
            return Lowered {
                signed: false,
                value: LlvmValue {
                    code: input.value.code,
                    ty: LlvmType::Ptr,
                    reg: Some(result),
                    in_reg: true,
                },
            };
        }
        self.pack_resource(input.value.code, bits, IrValue::Reg(result), count)
    }

    fn pack_resource(
        &mut self,
        mut code: Vec<Instruction>,
        bits: u32,
        result: IrValue,
        count: IrValue,
    ) -> Lowered {
        let ty = LlvmType::Struct(vec![LlvmType::Ptr, LlvmType::Int(bits)]);
        let with_pointer = self.allocate();
        let resource = self.allocate();
        code.extend([
            Instruction::InsertValue {
                target: with_pointer,
                aggregate: TypedValue {
                    ty: ty.clone(),
                    value: IrValue::ZeroInitializer,
                },
                value: TypedValue {
                    ty: LlvmType::Ptr,
                    value: result,
                },
                index: 0,
            },
            Instruction::InsertValue {
                target: resource,
                aggregate: TypedValue {
                    ty: ty.clone(),
                    value: IrValue::Reg(with_pointer),
                },
                value: TypedValue {
                    ty: LlvmType::Int(bits),
                    value: count,
                },
                index: 1,
            },
        ]);
        Lowered {
            value: LlvmValue {
                code,
                ty,
                reg: Some(resource),
                in_reg: true,
            },
            signed: false,
        }
    }

    fn allocation_count(
        &mut self,
        input: &mut Lowered,
        operand: IrValue,
        bits: u32,
        maximum: u128,
    ) -> (IrValue, Option<usize>) {
        let original_bits = match input.value.ty {
            LlvmType::Int(bits) => bits,
            _ => fail("allocation count is not an integer"),
        };
        let overflow = if original_bits > bits {
            let valid = self.allocate();
            input.value.code.push(Instruction::Compare {
                target: valid,
                condition: Condition::ULe,
                ty: input.value.ty.clone(),
                lhs: operand.clone(),
                rhs: IrValue::Integer(maximum as i128),
            });
            Some(valid)
        } else {
            None
        };
        let mut count = operand;
        if input.value.ty != LlvmType::Int(bits) {
            let target = self.allocate();
            input.value.code.push(Instruction::Cast {
                target,
                op: if original_bits > bits {
                    Cast::Trunc
                } else if input.signed {
                    Cast::SExt
                } else {
                    Cast::ZExt
                },
                value: TypedValue {
                    ty: input.value.ty.clone(),
                    value: count,
                },
                to: LlvmType::Int(bits),
            });
            count = IrValue::Reg(target);
        }
        (count, overflow)
    }
}
