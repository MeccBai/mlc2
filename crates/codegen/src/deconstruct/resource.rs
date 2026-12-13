use super::*;
use crate::instruction::{Condition, Operator};
use mlc_core::ast::types::TypeLookup;

impl IrGenerator {
    pub(super) fn drop_resource_elements(
        element: TypeIndex,
        slot: usize,
        pointer: usize,
        next: &mut usize,
        code: &mut Vec<Instruction>,
        package: &PackageSymbolTable,
    ) {
        let mut register = || {
            let result = *next;
            *next += 1;
            result
        };
        let count_slot = register();
        let count = register();
        let int = LlvmType::Int((package.target_layout().ptr_size * 8) as u32);
        code.extend([
            Instruction::Gep {
                target: count_slot,
                ty: LlvmType::Struct(vec![LlvmType::Ptr, int.clone()]),
                pointer: IrValue::Reg(slot),
                indices: [0, 1]
                    .map(|field| TypedValue {
                        ty: LlvmType::Int(32),
                        value: IrValue::Integer(field),
                    })
                    .to_vec(),
                inbounds: false,
            },
            Instruction::Load {
                target: count,
                ty: int.clone(),
                pointer: IrValue::Reg(count_slot),
                align: None,
            },
        ]);
        Self::for_elements(
            element,
            pointer,
            IrValue::Reg(count),
            next,
            code,
            package,
            |item, next, code| Self::append_drop(element, item, next, code, package),
        );
    }

    pub(crate) fn for_elements(
        element: TypeIndex,
        pointer: usize,
        count: IrValue,
        next: &mut usize,
        code: &mut Vec<Instruction>,
        package: &PackageSymbolTable,
        emit: impl FnOnce(usize, &mut usize, &mut Vec<Instruction>),
    ) {
        let index = *next;
        let valid = index + 1;
        let item = index + 2;
        let advanced = index + 3;
        *next += 4;
        let int = LlvmType::Int((package.target_layout().ptr_size * 8) as u32);
        let typed = |value| TypedValue {
            ty: int.clone(),
            value,
        };
        let start = format!("resource.drop.{index}.start");
        let head = format!("resource.drop.{index}.head");
        let body = format!("resource.drop.{index}.body");
        let step = format!("resource.drop.{index}.step");
        let end = format!("resource.drop.{index}.end");
        code.extend([
            Instruction::Branch {
                label: start.clone(),
            },
            Instruction::BasicBlock {
                label: start.clone(),
            },
            Instruction::Branch {
                label: head.clone(),
            },
            Instruction::BasicBlock {
                label: head.clone(),
            },
            Instruction::Phi {
                target: index,
                ty: int.clone(),
                incoming: vec![
                    (IrValue::Integer(0), start),
                    (IrValue::Reg(advanced), step.clone()),
                ],
            },
            Instruction::Compare {
                target: valid,
                condition: Condition::ULt,
                ty: int.clone(),
                lhs: IrValue::Reg(index),
                rhs: count,
            },
            Instruction::ConditionalBranch {
                condition: IrValue::Reg(valid),
                then_label: body.clone(),
                else_label: end.clone(),
            },
            Instruction::BasicBlock { label: body },
            Instruction::Gep {
                target: item,
                ty: Self::type_lowering(element, package),
                pointer: IrValue::Reg(pointer),
                indices: vec![typed(IrValue::Reg(index))],
                inbounds: false,
            },
        ]);
        emit(item, next, code);
        code.extend([
            Instruction::Branch {
                label: step.clone(),
            },
            Instruction::BasicBlock { label: step },
            Instruction::Operation {
                target: advanced,
                op: Operator::Add,
                ty: int.clone(),
                lhs: IrValue::Reg(index),
                rhs: IrValue::Integer(1),
            },
            Instruction::Branch { label: head },
            Instruction::BasicBlock { label: end },
        ]);
    }
}
