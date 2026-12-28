use super::*;
use crate::ast::linear::{ExprIdent, TempId};
use crate::expr::access::Projection;

impl Expander<'_> {
    // A non-consuming access keeps its temporary owner alive to the end of
    // the expression. Reuse the spill so a later field move clears that slot.
    pub(super) fn retain_temporary(
        &mut self,
        inst: &ExprInst,
        temps: &mut TempTable,
        code: &mut Vec<Instruction>,
    ) {
        let base = match inst {
            ExprInst::MemberAddress {
                base,
                consumes_base: false,
                ..
            } => base,
            ExprInst::IndexBase { source, .. }
            | ExprInst::DerefAddress { source, .. }
            | ExprInst::RefCopy { source, .. } => source,
            ExprInst::RefOf { place, .. }
            | ExprInst::MutRefOf { place, .. }
            | ExprInst::SubRef { place, .. } => place,
            _ => return,
        };
        let (ExprResult::TypedValue(id) | ExprResult::TypedPlace(id)) = base else {
            return;
        };
        let slot = temps.slot(id.id.0);
        if !slot.owner || !id.ty.has_res(self.symbols) {
            return;
        }
        slot.owner = false;
        let value = &mut slot.value.as_mut().unwrap().value;
        self.address(value);
        code.append(&mut value.code);
        self.borrowed_temporaries.push((id.ty, value.reg.unwrap()));
    }

    pub(super) fn snapshot_index_base(
        &mut self,
        source: &ExprResult,
        through_ref: bool,
        temps: &TempTable,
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
        temps: &TempTable,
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
                    if *through_ref {
                        Projection::UncheckedAggregate
                    } else {
                        Projection::Object
                    },
                );
                (dst.id, value)
            }
            ExprInst::IndexAddress {
                dst,
                pointer,
                owner,
                through_ref,
                index,
                constant_index,
                check_bounds,
                ..
            } => {
                let pointer = self
                    .linear_operand(&ExprResult::Value(*pointer), temps)
                    .value;
                (
                    dst.id,
                    self.emit_index(
                        *dst,
                        *owner,
                        if *through_ref {
                            Projection::PointerOffset
                        } else if *check_bounds || constant_index.is_some() {
                            // Securer validates fixed indices before code generation.
                            Projection::Object
                        } else {
                            Projection::UncheckedAggregate
                        },
                        *check_bounds,
                        pointer,
                        index,
                        temps,
                    ),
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
        projection: Projection,
        check_bounds: bool,
        mut pointer: LlvmValue,
        index: &ExprResult,
        temps: &TempTable,
    ) -> Lowered {
        let base = self.load(&mut pointer);
        let mut index = self.linear_operand(index, temps);
        let mut operand = self.load(&mut index.value);
        // LLVM GEP sign-extends narrow indices. Preserve unsigned source values.
        let length = check_bounds.then(|| {
            let CompileType::List(array) = self.symbols.get_type(owner).unqualified(self.symbols)
            else {
                unreachable!("bounds check requires a fixed array");
            };
            array.length
        });
        let minimum_width = if length.is_some_and(|length| length as u128 > i64::MAX as u128) {
            128
        } else {
            64
        };
        if !matches!(projection, Projection::PointerOffset)
            && let LlvmType::Int(bits) = index.value.ty
            && bits < minimum_width
            && (check_bounds || !index.signed)
        {
            let widened = LlvmType::Int(minimum_width);
            operand = self.convert_initializer(&mut index.value, operand, &widened, index.signed);
            index.value.ty = widened;
        }
        pointer.code.extend(index.value.code);
        if let Some(length) = length {
            self.guard_array_index(
                &mut pointer.code,
                index.value.ty.clone(),
                operand.clone(),
                length,
            );
        }
        self.emit_element_address(
            pointer.code,
            owner,
            dst.ty,
            base,
            TypedValue {
                ty: index.value.ty,
                value: operand,
            },
            projection,
        )
    }

    fn guard_array_index(
        &mut self,
        code: &mut Vec<Instruction>,
        ty: LlvmType,
        index: IrValue,
        length: usize,
    ) {
        let valid = self.allocate();
        let success = format!("index.valid.{valid}");
        let failure = format!("index.invalid.{valid}");
        code.push(Instruction::Compare {
            target: valid,
            condition: crate::instruction::Condition::ULt,
            ty,
            lhs: index,
            rhs: IrValue::Integer(length as i128),
        });
        code.push(Instruction::ConditionalBranch {
            condition: IrValue::Reg(valid),
            then_label: success.clone(),
            else_label: failure.clone(),
        });
        code.push(Instruction::BasicBlock { label: failure });
        self.runtime_failure(code, "array index out of bounds");
        code.push(Instruction::BasicBlock { label: success });
    }
}
