use super::*;

impl Expander<'_> {
    pub(super) fn emit_union(
        &mut self,
        owner: TypeIndex,
        tag: i128,
        mut value: LlvmValue,
    ) -> Lowered {
        let ty = IrGenerator::type_lowering(owner, self.symbols);
        let slot = self.allocate();
        let mut code = vec![
            Instruction::Alloca {
                target: slot,
                ty: ty.clone(),
                count: None,
                align: Some(owner.align(self.symbols)),
            },
            Instruction::Store {
                pointer: IrValue::Reg(slot),
                value: TypedValue {
                    ty: ty.clone(),
                    value: IrValue::ZeroInitializer,
                },
                align: None,
            },
        ];
        let operand = self.load(&mut value);
        code.extend(value.code);
        for (field, value) in [
            (
                0,
                TypedValue {
                    ty: LlvmType::Int(32),
                    value: IrValue::Integer(tag),
                },
            ),
            (
                1,
                TypedValue {
                    ty: value.ty,
                    value: operand,
                },
            ),
        ] {
            let target = self.allocate();
            code.push(Instruction::Gep {
                target,
                ty: ty.clone(),
                pointer: IrValue::Reg(slot),
                indices: vec![
                    TypedValue {
                        ty: LlvmType::Int(32),
                        value: IrValue::Integer(0),
                    },
                    TypedValue {
                        ty: LlvmType::Int(32),
                        value: IrValue::Integer(field),
                    },
                ],
                inbounds: false,
            });
            code.push(Instruction::Store {
                pointer: IrValue::Reg(target),
                value,
                align: None,
            });
        }
        Lowered {
            signed: false,
            value: LlvmValue {
                code,
                ty,
                reg: Some(slot),
                in_reg: false,
            },
        }
    }
}
