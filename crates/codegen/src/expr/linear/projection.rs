use super::*;
use crate::ast::linear::{ExprIdent, TempId};

impl Expander<'_> {
    pub(super) fn snapshot_index_base(
        &mut self,
        source: &ExprResult,
        through_ref: bool,
        temps: &TempTable<Lowered>,
    ) -> Lowered {
        let mut value = self.linear_operand(source, temps).value;
        let pointer = if through_ref {
            self.reference_pointer(&mut value)
        } else {
            self.address(&mut value)
        };
        let IrValue::Reg(reg) = pointer else {
            unreachable!()
        };
        value.ty = LlvmType::Ptr;
        value.reg = Some(reg);
        value.in_reg = true;
        Lowered {
            value,
            signed: false,
        }
    }

    pub(super) fn emit_linear_projection(
        &mut self,
        instruction: &ExprInst,
        temps: &TempTable<Lowered>,
    ) -> (TempId, Lowered) {
        match instruction {
            ExprInst::MemberAddress {
                dst,
                base,
                owner,
                through_ref,
                field,
                ..
            } => {
                let ptr = self.snapshot_index_base(base, *through_ref, temps).value;
                let value = self.emit_element_address(
                    ptr.code,
                    *owner,
                    dst.ty,
                    IrValue::Reg(ptr.reg.unwrap()),
                    TypedValue {
                        ty: LlvmType::Int(32),
                        value: IrValue::Integer(*field as i128),
                    },
                    false,
                );
                (dst.id, value)
            }
            ExprInst::IndexAddress {
                dst,
                pointer,
                owner,
                through_ref,
                index,
                ..
            } => {
                let pointer = self
                    .linear_operand(&ExprResult::Value(*pointer), temps)
                    .value;
                (
                    dst.id,
                    self.emit_index(*dst, *owner, *through_ref, pointer, index, temps),
                )
            }
            ExprInst::DerefAddress { dst, source, .. } => {
                let mut value = self.linear_operand(source, temps).value;
                self.reference_pointer(&mut value);
                value.ty = IrGenerator::type_lowering(dst.ty, self.symbols);
                value.in_reg = false;
                (
                    dst.id,
                    Lowered {
                        signed: self.signed(dst.ty),
                        value,
                    },
                )
            }
            _ => unreachable!("expected a typed place projection"),
        }
    }

    fn emit_index(
        &mut self,
        dst: ExprIdent,
        owner: TypeIndex,
        through_ref: bool,
        mut pointer: LlvmValue,
        index: &ExprResult,
        temps: &TempTable<Lowered>,
    ) -> Lowered {
        let base = self.load(&mut pointer);
        let mut index = self.linear_operand(index, temps).value;
        let operand = self.load(&mut index);
        pointer.code.extend(index.code);
        self.emit_element_address(
            pointer.code,
            owner,
            dst.ty,
            base,
            TypedValue {
                ty: index.ty,
                value: operand,
            },
            through_ref,
        )
    }
}
