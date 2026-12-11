use super::*;
use crate::func::ParameterMode;

impl FunctionGenerator<'_> {
    pub(super) fn parameters(&mut self, params: &[(TypeIndex, String)]) {
        let logical: Vec<_> = params.iter().filter(|(_, name)| name != "...").collect();
        if logical.len() != self.abi.params().len()
            || logical
                .iter()
                .zip(self.abi.params())
                .any(|((ty, _), mapping)| *ty != mapping.source)
        {
            fail("Function ABI mapping does not match source parameters");
        }
        let mut parameter = 0;
        let mut source_parameter = 0;
        if let Some(hidden) = self.abi.result().hidden.first() {
            self.return_slot = Some(LlvmValue {
                code: vec![],
                ty: hidden.ty.clone(),
                reg: Some(parameter),
                in_reg: false,
            });
            parameter += 1;
        } else if self.abi.result().ty != LlvmType::Void {
            let ty = if self.abi.result().parts.is_empty() {
                self.abi.result().ty.clone()
            } else {
                IrGenerator::type_lowering(self.abi.result().source.unwrap(), self.package)
            };
            self.return_slot = Some(self.storage(ty));
        }
        if let Some(receiver) = self.abi.receiver() {
            let ty = receiver.source;
            let value = LlvmValue {
                code: vec![],
                ty: receiver.lowered[0].ty.clone(),
                reg: Some(parameter),
                in_reg: true,
            };
            let storage = self.storage(value.ty.clone());
            self.entry.push(Instruction::Store {
                pointer: IrValue::Reg(storage.reg.unwrap()),
                value: TypedValue {
                    ty: value.ty,
                    value: IrValue::Reg(parameter),
                },
                align: None,
            });
            self.debug_parameter("self", &storage, source_parameter);
            self.bind("self".into(), ty, storage);
            source_parameter += 1;
            parameter += 1;
        }
        let mappings = self.abi.params().to_vec();
        for (ordinal, ((ty, name), mapping)) in params
            .iter()
            .filter(|(_, name)| name != "...")
            .zip(mappings)
            .enumerate()
        {
            if mapping.lowered.len() > 1 {
                let parts: Vec<_> = mapping
                    .lowered
                    .iter()
                    .enumerate()
                    .map(|(index, part)| {
                        if part.mode != ParameterMode::Direct {
                            fail("Non-direct split parameter");
                        }
                        TypedValue {
                            ty: part.ty.clone(),
                            value: IrValue::Reg(parameter + index),
                        }
                    })
                    .collect();
                let (next, mut value) =
                    LlvmFunc::merge_parameter(self.next_reg, *ty, &parts, self.package);
                self.next_reg = next;
                self.entry.append(&mut value.code);
                self.debug_parameter(name, &value, source_parameter + ordinal);
                self.bind(name.clone(), *ty, value);
                parameter += parts.len();
                continue;
            }
            let lowered = mapping
                .lowered
                .first()
                .unwrap_or_else(|| fail("Empty parameter mapping"));
            let value = if lowered.mode == ParameterMode::Direct {
                let storage = self.storage(lowered.ty.clone());
                self.entry.push(Instruction::Store {
                    pointer: IrValue::Reg(storage.reg.unwrap()),
                    value: TypedValue {
                        ty: lowered.ty.clone(),
                        value: IrValue::Reg(parameter),
                    },
                    align: None,
                });
                storage
            } else {
                LlvmValue {
                    code: vec![],
                    ty: lowered.ty.clone(),
                    reg: Some(parameter),
                    in_reg: false,
                }
            };
            self.debug_parameter(name, &value, source_parameter + ordinal);
            self.bind(name.clone(), *ty, value);
            parameter += 1;
        }
    }
}
