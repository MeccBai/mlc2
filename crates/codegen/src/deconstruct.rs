use super::{
    IrGenerator,
    instruction::{Instruction, InstructionBuffer, IrValue, LlvmType, TypedValue},
};
use crate::ast::{
    TypeIndex,
    symbols::PackageSymbolTable,
    types::{CompileType, UnitType, unit_type::resource::DropAction},
};
use mlc_semantic::ast::ops::*;
mod policy;
#[path = "deconstruct/resource.rs"]
mod resource;

impl IrGenerator {
    pub(super) fn append_drop(
        ty: TypeIndex,
        slot: usize,
        next: &mut usize,
        code: &mut Vec<Instruction>,
        package: &PackageSymbolTable,
    ) {
        match package.get_type(ty).unqualified(package) {
            CompileType::Ref(reference) if reference.ownership => {
                let resource_type = Self::type_lowering(ty, package);
                let pointer = *next;
                *next += 1;
                code.push(Instruction::Load {
                    target: pointer,
                    ty: LlvmType::Ptr,
                    pointer: IrValue::Reg(slot),
                    align: None,
                });
                let present = *next;
                *next += 1;
                let drop = format!("resource.{pointer}.drop");
                let end = format!("resource.{pointer}.end");
                code.extend([
                    Instruction::Compare {
                        target: present,
                        condition: super::instruction::Condition::Ne,
                        ty: LlvmType::Ptr,
                        lhs: IrValue::Reg(pointer),
                        rhs: IrValue::Null,
                    },
                    Instruction::ConditionalBranch {
                        condition: IrValue::Reg(present),
                        then_label: drop.clone(),
                        else_label: end.clone(),
                    },
                    Instruction::BasicBlock { label: drop },
                ]);
                if reference.level == 1 && reference.base.has_res(package) {
                    Self::drop_resource_elements(
                        reference.base,
                        slot,
                        pointer,
                        next,
                        code,
                        package,
                    );
                }
                code.push(Instruction::Call {
                    target: None,
                    func: IrValue::Global("free".into()),
                    return_type: LlvmType::Void,
                    args: vec![TypedValue {
                        ty: LlvmType::Ptr,
                        value: IrValue::Reg(pointer),
                    }],
                    variadic_params: None,
                });
                code.push(Instruction::Store {
                    pointer: IrValue::Reg(slot),
                    value: TypedValue {
                        ty: resource_type,
                        value: IrValue::ZeroInitializer,
                    },
                    align: None,
                });
                code.extend([
                    Instruction::Branch { label: end.clone() },
                    Instruction::BasicBlock { label: end },
                ]);
            }
            CompileType::Unit(unit) => {
                if let Some(body) = &unit.deconstruct {
                    code.push(Instruction::Call {
                        target: None,
                        func: IrValue::Global(crate::linkage::name(&body.name).into_owned()),
                        return_type: LlvmType::Void,
                        args: vec![TypedValue {
                            ty: LlvmType::Ptr,
                            value: IrValue::Reg(slot),
                        }],
                        variadic_params: None,
                    });
                }
            }
            CompileType::List(list) if list.element_type.has_res(package) => {
                for index in (0..list.length).rev() {
                    let element = *next;
                    *next += 1;
                    code.push(Instruction::Gep {
                        target: element,
                        ty: Self::type_lowering(ty, package),
                        pointer: IrValue::Reg(slot),
                        indices: vec![
                            TypedValue {
                                ty: LlvmType::Int(32),
                                value: IrValue::Integer(0),
                            },
                            TypedValue {
                                ty: LlvmType::Int(64),
                                value: IrValue::Integer(index as i128),
                            },
                        ],
                        inbounds: true,
                    });
                    Self::append_drop(list.element_type, element, next, code, package);
                }
            }
            _ => {}
        }
    }
    /// Emit an addressable release callback for a concrete owner.
    pub(super) fn release_thunk(
        &mut self,
        adapter: mlc_semantic::ast::linear::ReleaseAdapter,
        name: &IrValue,
        package: &PackageSymbolTable,
    ) {
        let ty = adapter.ty;
        use std::fmt::Write;
        writeln!(
            self.auxiliary_ir,
            "define internal void {name}(ptr %r0) {{\nentry:"
        )
        .unwrap();
        let mut next = 1;
        let slot = if let Some(count_field) = adapter.count_field {
            let bits = mlc_type::Lookup::target_layout(package).ptr_size * 8;
            writeln!(
                self.auxiliary_ir,
                "  %r1 = alloca {{ ptr, i{bits} }}
  %data = load ptr, ptr %r0
  store ptr %data, ptr %r1
  %length = getelementptr ptr, ptr %r0, i32 {count_field}
  %n = load i{bits}, ptr %length
  %count = getelementptr ptr, ptr %r1, i32 1
  store i{bits} %n, ptr %count"
            )
            .unwrap();
            next = 2;
            1
        } else {
            0
        };
        let mut code = Vec::new();
        Self::append_drop(ty, slot, &mut next, &mut code, package);
        self.add_resources(&[], &["free".into()], package);
        InstructionBuffer { instructions: code }
            .write_to(&mut self.auxiliary_ir)
            .expect("release body");
        self.auxiliary_ir.push_str("  ret void\n}\n");
    }
    /// 仅翻译解析阶段构建好的析构体，不重新决定成员清理顺序。
    pub(super) fn add_deconstruct(&mut self, unit: &UnitType, package: &PackageSymbolTable) {
        let Some(body) = &unit.deconstruct else {
            return;
        };
        if !self.remember_symbol(format!("definition::{}", body.name)) {
            return;
        }
        let mut code = Vec::new();
        let mut next = 1;
        match unit.drop_action().expect("prepared destructor") {
            DropAction::Release(policy) => self.drop_handle(unit, policy, &mut code, package),
            DropAction::Variant(fields) => {
                Self::variant_deconstruct(unit, fields, &mut next, &mut code, package)
            }
            DropAction::Fields(fields) => {
                for member in fields {
                    let slot = next;
                    next += 1;
                    code.push(Instruction::Gep {
                        target: slot,
                        ty: Self::unit_lowering(unit, package),
                        pointer: IrValue::Reg(0),
                        indices: vec![
                            TypedValue {
                                ty: LlvmType::Int(32),
                                value: IrValue::Integer(0),
                            },
                            TypedValue {
                                ty: LlvmType::Int(32),
                                value: IrValue::Integer(member.index as i128),
                            },
                        ],
                        inbounds: true,
                    });
                    Self::append_drop(member.ty, slot, &mut next, &mut code, package);
                }
            }
        }
        code.push(Instruction::Return { value: None });
        self.add_resources(&[], &["free".into()], package);
        // pub 不等于 export；合并同一具体类型在不同 OBJ 中的内部生成实现。
        let name = IrValue::Global(crate::linkage::name(&body.name).into_owned()).to_string();
        let comdat = if self.coff {
            // COFF requires an explicit COMDAT group to merge ODR definitions.
            let group = format!("${}", &name[1..]);
            self.header.push_str(&format!("{group} = comdat any\n"));
            format!(" comdat({group})")
        } else {
            String::new()
        };
        self.auxiliary_ir.push_str(&format!(
            "define linkonce_odr void {name}(ptr %r0){comdat} {{\nentry:\n"
        ));
        if let Some((field, index)) = body.indirect {
            use std::fmt::Write;
            writeln!(
                self.auxiliary_ir,
                "  %field = getelementptr ptr, ptr %r0, i32 {field}
  %record = load ptr, ptr %field
  %present = icmp ne ptr %record, null
  br i1 %present, label %drop, label %done
drop:
  %slot = getelementptr ptr, ptr %record, i32 {index}
  %release = load ptr, ptr %slot
  call void %release(ptr %r0)
  store {} zeroinitializer, ptr %r0
  br label %done
done:",
                Self::unit_lowering(unit, package)
            )
            .unwrap();
        }
        InstructionBuffer { instructions: code }
            .write_to(&mut self.auxiliary_ir)
            .expect("String write");
        self.auxiliary_ir.push_str("}\n");
    }
}
