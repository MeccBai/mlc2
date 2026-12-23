use super::*;
use mlc_semantic::ast::linear::VariableId;
use mlc_semantic::ast::ops::*;

impl FunctionGenerator<'_> {
    fn bind_match_guards(&mut self, guards: &[(TypeIndex, usize)]) {
        for &(ty, slot) in guards {
            self.variables.push(
                "$match_owner".into(),
                ty,
                LlvmValue {
                    code: vec![],
                    ty: IrGenerator::type_lowering(ty, self.package),
                    reg: Some(slot),
                    in_reg: false,
                },
            );
        }
    }

    pub(super) fn variant_match(
        &mut self,
        value: Expr,
        owner: TypeIndex,
        owned: bool,
        branches: &[(usize, VariableId, Vec<Stmt>)],
        default: Option<&[Stmt]>,
    ) {
        let llvm_type = IrGenerator::type_lowering(owner, self.package);
        let storage = if owned {
            let slot = self.storage_aligned(llvm_type.clone(), Some(owner.align(self.package)));
            self.store_range(value, &slot, true);
            self.finish_temporaries();
            slot
        } else {
            self.expression(value)
        };
        // A borrowed payload must keep its temporary owner alive through the
        // selected arm, including early exits through return or break.
        let guards = std::mem::take(&mut self.temporaries);
        let pointer = if owned {
            IrValue::Reg(storage.reg.unwrap())
        } else {
            self.load(&storage)
        };
        let tag_slot = self.allocate();
        self.code.push(Instruction::Gep {
            target: tag_slot,
            ty: llvm_type.clone(),
            pointer: pointer.clone(),
            indices: vec![
                TypedValue {
                    ty: LlvmType::Int(32),
                    value: IrValue::Integer(0),
                },
                TypedValue {
                    ty: LlvmType::Int(32),
                    value: IrValue::Integer(0),
                },
            ],
            inbounds: true,
        });
        let tag = self.allocate();
        self.code.push(Instruction::Load {
            target: tag,
            ty: LlvmType::Int(32),
            pointer: IrValue::Reg(tag_slot),
            align: None,
        });
        let payload = self.allocate();
        self.code.push(Instruction::Gep {
            target: payload,
            ty: llvm_type,
            pointer,
            indices: vec![
                TypedValue {
                    ty: LlvmType::Int(32),
                    value: IrValue::Integer(0),
                },
                TypedValue {
                    ty: LlvmType::Int(32),
                    value: IrValue::Integer(1),
                },
            ],
            inbounds: true,
        });
        let end = self.label("variant.end");
        let invalid = self.label("variant.invalid");
        let labels = branches
            .iter()
            .map(|_| self.label("variant.arm"))
            .collect::<Vec<_>>();
        self.code.push(Instruction::Switch {
            value: TypedValue {
                ty: LlvmType::Int(32),
                value: IrValue::Reg(tag),
            },
            default: invalid.clone(),
            cases: branches
                .iter()
                .zip(&labels)
                .map(|((index, _, _), label)| {
                    let tag = mlc_semantic::ast::types::UnionType::tag_for_index(*index);
                    (IrValue::Integer(tag), label.clone())
                })
                .collect(),
        });
        self.terminated = true;
        let mut falls = false;
        for ((_, variable, body), label) in branches.iter().zip(labels) {
            self.block(label);
            let mark = self.variables.position();
            self.bind_match_guards(&guards);
            let debug_scope = self.begin_debug_scope(Some(variable.declaration));
            // The active payload is the branch local. Only that local owns it.
            let storage = if owned {
                LlvmValue {
                    code: vec![],
                    ty: IrGenerator::type_lowering(variable.ty, self.package),
                    reg: Some(payload),
                    in_reg: false,
                }
            } else {
                let storage = self.storage(LlvmType::Ptr);
                self.code.push(Instruction::Store {
                    pointer: IrValue::Reg(storage.reg.unwrap()),
                    value: TypedValue {
                        ty: LlvmType::Ptr,
                        value: IrValue::Reg(payload),
                    },
                    align: None,
                });
                storage
            };
            self.debug_variable(variable, &storage, None);
            self.bind(variable.name.clone(), variable.ty, storage);
            falls |= self.scope_from(body, end.clone(), mark);
            self.end_debug_scope(debug_scope);
        }
        self.block(invalid);
        if let Some(body) = default {
            let mark = self.variables.position();
            self.bind_match_guards(&guards);
            if owned && owner.has_res(self.package) {
                self.variables.push("$unmatched".into(), owner, storage);
            }
            falls |= self.scope_from(body, end.clone(), mark);
        } else {
            self.code.push(Instruction::Unreachable);
            self.terminated = true;
        }
        if falls {
            self.block(end);
        }
    }
}
