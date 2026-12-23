use super::*;
use mlc_semantic::ast::ops::*;

impl Expander<'_> {
    pub(super) fn emit_union(
        &mut self,
        owner: TypeIndex,
        tag: i128,
        mut value: LlvmValue,
        destination: Option<Destination<'_>>,
    ) -> Lowered {
        let ty = IrGenerator::type_lowering(owner, self.symbols);
        let operand = self.load(&mut value);
        let mut code = value.code;
        let slot = self.initializer_slot(&mut code, &ty, owner.align(self.symbols), destination);
        code.push(Instruction::Store {
            pointer: IrValue::Reg(slot),
            value: TypedValue {
                ty: ty.clone(),
                value: IrValue::ZeroInitializer,
            },
            align: None,
        });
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
                inbounds: true,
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
