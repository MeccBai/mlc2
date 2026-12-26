use super::*;
use crate::memory;
use mlc_semantic::ast::linear::ConstantData;
use mlc_semantic::ast::ops::*;

impl Expander<'_> {
    pub(super) fn emit_constant_data(&mut self, value: &ConstantData) -> Lowered {
        let (ty, values, structure) = match value {
            ConstantData::Scalar(literal) => return self.constant(literal),
            ConstantData::String(value) => return self.string(value, None),
            ConstantData::StringPointer(value) => {
                let text = self.string(value, None);
                return self.emit_intrinsic(
                    mlc_semantic::ast::linear::Intrinsic::StrPtr,
                    std::iter::once(text),
                );
            }
            ConstantData::Array { ty, values } => (*ty, values, false),
            ConstantData::Unit { ty, values } => (*ty, values, true),
        };
        let fields = values
            .iter()
            .map(|child| {
                let mut value = self.emit_constant_data(child).value;
                let operand = self.load(&mut value);
                (
                    value.code,
                    TypedValue {
                        ty: value.ty,
                        value: operand,
                    },
                )
            })
            .collect();
        self.emit_aggregate(ty, structure, fields, None)
    }
    pub(super) fn emit_aggregate(
        &mut self,
        owner: TypeIndex,
        structure: bool,
        mut initializers: Vec<(Vec<Instruction>, TypedValue)>,
        destination: Option<Destination<'_>>,
    ) -> Lowered {
        let ty = IrGenerator::type_lowering(owner, self.symbols);
        let mut code = Vec::new();
        // Read all fields before writing to a destination that may alias them.
        for (instructions, _) in &mut initializers {
            code.append(instructions);
        }
        let slot = self.initializer_slot(&mut code, &ty, owner.align(self.symbols), destination);
        if !structure && let Some(value) = IrGenerator::nonzero_null(owner, self.symbols) {
            code.push(Instruction::Store {
                pointer: IrValue::Reg(slot),
                value: TypedValue {
                    ty: ty.clone(),
                    value,
                },
                align: None,
            });
        } else if !structure {
            code.push(memory::zero(
                IrValue::Reg(slot),
                owner.size(self.symbols.arenas()),
            ));
        }
        for (index, (_, value)) in initializers.into_iter().enumerate() {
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
                        ty: LlvmType::Int(if structure { 32 } else { 64 }),
                        value: IrValue::Integer(index as i128),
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

    pub(super) fn convert_initializer(
        &mut self,
        value: &mut LlvmValue,
        operand: IrValue,
        to: &LlvmType,
        signed: bool,
    ) -> IrValue {
        self.convert_operand(&mut value.code, &value.ty, operand, to, signed)
    }

    pub(super) fn convert_operand(
        &mut self,
        code: &mut Vec<Instruction>,
        from: &LlvmType,
        operand: IrValue,
        to: &LlvmType,
        signed: bool,
    ) -> IrValue {
        use crate::instruction::Cast;
        if from == to {
            return operand;
        }
        let op = match (from, to) {
            (LlvmType::Int(a), LlvmType::Int(b)) if a > b => Cast::Trunc,
            (LlvmType::Int(_), LlvmType::Int(_)) if signed => Cast::SExt,
            (LlvmType::Int(_), LlvmType::Int(_)) => Cast::ZExt,
            (LlvmType::Float, LlvmType::Double) => Cast::FPExt,
            (LlvmType::Double, LlvmType::Float) => Cast::FPTrunc,
            (LlvmType::Int(_), LlvmType::Float | LlvmType::Double) if signed => Cast::SIToFP,
            (LlvmType::Int(_), LlvmType::Float | LlvmType::Double) => Cast::UIToFP,
            _ => fail("Checked initializer field type mismatch"),
        };
        let target = self.allocate();
        code.push(Instruction::Cast {
            target,
            op,
            value: TypedValue {
                ty: from.clone(),
                value: operand,
            },
            to: to.clone(),
        });
        IrValue::Reg(target)
    }

    pub(super) fn initializer_slot(
        &mut self,
        code: &mut Vec<Instruction>,
        ty: &LlvmType,
        align: usize,
        destination: Option<Destination<'_>>,
    ) -> usize {
        if let Some(slot) = destination.and_then(|target| target.address(ty)) {
            return slot;
        }
        let target = self.allocate();
        code.push(Instruction::Alloca {
            target,
            ty: ty.clone(),
            count: None,
            align: Some(align),
        });
        target
    }

    pub(super) fn string(&mut self, value: &str, expected: Option<TypeIndex>) -> Lowered {
        self.string_into(value, expected, None)
    }

    pub(super) fn string_into(
        &mut self,
        value: &str,
        expected: Option<TypeIndex>,
        destination: Option<Destination<'_>>,
    ) -> Lowered {
        if expected.is_none_or(|ty| {
            matches!(
                self.symbols.get_type(ty).unqualified(self.symbols),
                CompileType::Str
            )
        }) {
            let mut bytes = value.as_bytes().to_vec();
            bytes.push(0);
            let name = self.strings.name(&bytes);
            let pointer = self.allocate();
            let aggregate = self.allocate();
            let result = self.allocate();
            let ty = LlvmType::Struct(vec![LlvmType::Ptr, LlvmType::Int(64)]);
            let code = vec![
                Instruction::StringConstant {
                    name: name.clone(),
                    bytes,
                },
                Instruction::Gep {
                    target: pointer,
                    ty: LlvmType::Int(8),
                    pointer: IrValue::Global(name),
                    indices: vec![TypedValue {
                        ty: LlvmType::Int(64),
                        value: IrValue::Integer(0),
                    }],
                    inbounds: true,
                },
                Instruction::InsertValue {
                    target: aggregate,
                    aggregate: TypedValue {
                        ty: ty.clone(),
                        value: IrValue::ZeroInitializer,
                    },
                    value: TypedValue {
                        ty: LlvmType::Ptr,
                        value: IrValue::Reg(pointer),
                    },
                    index: 0,
                },
                Instruction::InsertValue {
                    target: result,
                    aggregate: TypedValue {
                        ty: ty.clone(),
                        value: IrValue::Reg(aggregate),
                    },
                    value: TypedValue {
                        ty: LlvmType::Int(64),
                        value: IrValue::Integer(value.len() as i128),
                    },
                    index: 1,
                },
            ];
            return Lowered {
                signed: false,
                value: LlvmValue {
                    code,
                    ty,
                    reg: Some(result),
                    in_reg: true,
                },
            };
        }
        // Explicit byte-array destinations retain their existing copy semantics.
        let bytes = value.as_bytes().to_vec();
        let name = self.strings.name(&bytes);
        let length = expected
            .map(
                |ty| match self.symbols.get_type(ty).unqualified(self.symbols) {
                    CompileType::List(array) => array.length,
                    _ => fail("Checked string destination is not an array"),
                },
            )
            .unwrap_or(bytes.len());
        if length < bytes.len() {
            fail("Checked string exceeds destination capacity");
        }
        let ty = LlvmType::Array {
            element: Box::new(LlvmType::Int(8)),
            length,
        };
        let mut code = vec![Instruction::StringConstant {
            name: name.clone(),
            bytes: bytes.clone(),
        }];
        let slot = self.initializer_slot(&mut code, &ty, 1, destination);
        if length > bytes.len() {
            code.push(memory::zero(IrValue::Reg(slot), length));
        }
        code.push(memory::copy(
            IrValue::Reg(slot),
            IrValue::Global(name),
            bytes.len(),
        ));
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
