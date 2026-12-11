use super::*;
use mlc_core::ast::linear::VariableId;

impl FunctionGenerator<'_> {
    pub(super) fn variant_match(
        &mut self,
        value: Expr,
        owner: TypeIndex,
        branches: &[(usize, VariableId, Vec<Stmt>)],
        default: Option<&[Stmt]>,
    ) {
        let value = self.expression(value);
        let pointer = self.load(&value);
        let llvm_type = IrGenerator::type_lowering(owner, self.package);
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
            inbounds: false,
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
            inbounds: false,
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
                    let tag = mlc_core::ast::types::UnionType::tag_for_index(*index);
                    (IrValue::Integer(tag), label.clone())
                })
                .collect(),
        });
        self.terminated = true;
        let mut falls = false;
        for ((_, variable, body), label) in branches.iter().zip(labels) {
            self.block(label);
            let mark = self.variables.position();
            let debug_scope = self.begin_debug_scope(Some(variable.declaration));
            let storage = self.storage(LlvmType::Ptr);
            self.code.push(Instruction::Store {
                pointer: IrValue::Reg(storage.reg.unwrap()),
                value: TypedValue {
                    ty: LlvmType::Ptr,
                    value: IrValue::Reg(payload),
                },
                align: None,
            });
            self.debug_variable(variable, &storage, None);
            self.bind(variable.name.clone(), variable.ty, storage);
            falls |= self.scope(body, end.clone());
            self.bindings.remove(&variable.name);
            self.variables.restore(mark);
            self.end_debug_scope(debug_scope);
        }
        self.block(invalid);
        if let Some(body) = default {
            falls |= self.scope(body, end.clone());
        } else {
            self.code.push(Instruction::Unreachable);
            self.terminated = true;
        }
        if falls {
            self.block(end);
        }
    }
}
