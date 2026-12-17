use super::*;

pub(super) enum Projection {
    Object,
    UncheckedAggregate,
    PointerOffset,
}

impl Expander<'_> {
    pub(super) fn address(&mut self, value: &mut LlvmValue) -> IrValue {
        let reg = value.reg.unwrap_or_else(|| unsupported("void address"));
        if !value.in_reg {
            return IrValue::Reg(reg);
        }
        let slot = self.allocate();
        value.code.push(Instruction::Alloca {
            target: slot,
            ty: value.ty.clone(),
            count: None,
            align: None,
        });
        value.code.push(Instruction::Store {
            pointer: IrValue::Reg(slot),
            value: TypedValue {
                ty: value.ty.clone(),
                value: IrValue::Reg(reg),
            },
            align: None,
        });
        value.reg = Some(slot);
        value.in_reg = false;
        IrValue::Reg(slot)
    }

    pub(super) fn emit_element_address(
        &mut self,
        mut code: Vec<Instruction>,
        owner: TypeIndex,
        result: TypeIndex,
        pointer: IrValue,
        index: TypedValue,
        projection: Projection,
    ) -> Lowered {
        let target = self.allocate();
        let indices = if matches!(projection, Projection::PointerOffset) {
            vec![index]
        } else {
            vec![
                TypedValue {
                    ty: LlvmType::Int(32),
                    value: IrValue::Integer(0),
                },
                index,
            ]
        };
        code.push(Instruction::Gep {
            target,
            ty: IrGenerator::type_lowering(owner, self.symbols),
            pointer,
            indices,
            inbounds: matches!(projection, Projection::Object),
        });
        Lowered {
            signed: self.signed(result),
            value: LlvmValue {
                code,
                ty: IrGenerator::type_lowering(result, self.symbols),
                reg: Some(target),
                in_reg: false,
            },
        }
    }
}
