use super::*;
use crate::ast::types::unit_type::resource::Policy;
use crate::instruction::Condition;
use mlc_semantic::ast::ops::*;

impl IrGenerator {
    // The policy wrapper has exactly one field, at offset zero.
    pub(super) fn drop_handle(
        &mut self,
        unit: &UnitType,
        policy: &Policy,
        code: &mut Vec<Instruction>,
        package: &PackageSymbolTable,
    ) {
        let ty = Self::type_lowering(unit.members[0].member_type, package);
        let null = if ty == LlvmType::Ptr {
            IrValue::Null
        } else {
            IrValue::Integer(policy.declaration.null.0.unwrap())
        };
        let function = package.get_function(policy.release(), false);
        let abi = self.add_function_decl(function, package);
        code.extend([
            Instruction::Load {
                target: 1,
                ty: ty.clone(),
                pointer: IrValue::Reg(0),
                align: None,
            },
            Instruction::Compare {
                target: 2,
                condition: Condition::Ne,
                ty: ty.clone(),
                lhs: IrValue::Reg(1),
                rhs: null.clone(),
            },
            Instruction::ConditionalBranch {
                condition: IrValue::Reg(2),
                then_label: "release".into(),
                else_label: "done".into(),
            },
            Instruction::BasicBlock {
                label: "release".into(),
            },
            Instruction::Call {
                target: None,
                func: IrValue::Global(abi.name().into()),
                return_type: function
                    .ret_type
                    .map_or(LlvmType::Void, |t| Self::type_lowering(t, package)),
                args: vec![TypedValue {
                    ty: ty.clone(),
                    value: IrValue::Reg(1),
                }],
                variadic_params: None,
            },
            Instruction::Store {
                pointer: IrValue::Reg(0),
                value: TypedValue { ty, value: null },
                align: None,
            },
            Instruction::Branch {
                label: "done".into(),
            },
            Instruction::BasicBlock {
                label: "done".into(),
            },
        ]);
    }

    /// None means the entire representation can use LLVM zeroinitializer.
    pub(crate) fn nonzero_null(ty: TypeIndex, package: &PackageSymbolTable) -> Option<IrValue> {
        if !ty.has_res(package) {
            return None;
        }
        let lower = |t| Self::type_lowering(t, package);
        match package.get_type(ty).unqualified(package) {
            CompileType::Unit(unit) if unit.variant.is_none() => {
                if let Some(policy) = &unit.resource {
                    let n = policy.declaration.null.0.filter(|n| *n != 0)?;
                    return Some(IrValue::Val(format!(
                        "{{ {} {n} }}",
                        lower(unit.members[0].member_type)
                    )));
                }
                let fields = unit
                    .members
                    .iter()
                    .map(|m| Self::nonzero_null(m.member_type, package))
                    .collect::<Vec<_>>();
                if fields.iter().all(Option::is_none) {
                    return None;
                }
                let fields = unit
                    .members
                    .iter()
                    .zip(fields)
                    .map(|(m, v)| {
                        format!(
                            "{} {}",
                            lower(m.member_type),
                            v.unwrap_or(IrValue::ZeroInitializer)
                        )
                    })
                    .collect::<Vec<_>>();
                Some(IrValue::Val(format!("{{ {} }}", fields.join(", "))))
            }
            CompileType::List(list) => {
                let item = Self::nonzero_null(list.element_type, package)?;
                let text = format!("{} {item}", lower(list.element_type));
                Some(IrValue::Val(format!(
                    "[{}]",
                    vec![text; list.length].join(", ")
                )))
            }
            _ => None,
        }
    }
}
