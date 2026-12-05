use super::*;

impl Expander<'_> {
    pub(super) fn terminate(&mut self, kind: Builtin, arguments: &[Expression]) -> Lowered {
        let mut code = Vec::new();
        // Evaluate the reason once before writing the diagnostic.
        let message = if kind == Builtin::Panic {
            let mut text = self.expression(&arguments[0]).value;
            let value = self.load(&mut text);
            code.extend(text.code);
            Some(TypedValue { ty: text.ty, value })
        } else {
            None
        };
        let location = if kind == Builtin::Abort {
            &arguments[0]
        } else {
            &arguments[1]
        };
        let mut location = self.expression(location).value;
        let location_value = self.load(&mut location);
        code.extend(location.code);
        self.write_stderr(
            &mut code,
            TypedValue {
                ty: location.ty,
                value: location_value,
            },
        );
        let text = if kind == Builtin::Abort {
            ": abort\n"
        } else {
            ": panic: "
        };
        let literal = Expression::InitListE(
            crate::ast::expression::InitialList::from_string(text.into()),
            self.current_span,
        );
        let mut prefix = self.expression(&literal).value;
        let prefix_value = self.load(&mut prefix);
        code.extend(prefix.code);
        self.write_stderr(
            &mut code,
            TypedValue {
                ty: prefix.ty,
                value: prefix_value,
            },
        );
        if let Some(message) = message {
            self.write_stderr(&mut code, message);
            let literal = Expression::InitListE(
                crate::ast::expression::InitialList::from_string("\n".into()),
                self.current_span,
            );
            let mut newline = self.expression(&literal).value;
            let value = self.load(&mut newline);
            code.extend(newline.code);
            self.write_stderr(
                &mut code,
                TypedValue {
                    ty: newline.ty,
                    value,
                },
            );
        }
        code.push(Instruction::Call {
            target: None,
            func: IrValue::Global("exit".into()),
            return_type: LlvmType::Void,
            args: vec![TypedValue {
                ty: LlvmType::Int(32),
                value: IrValue::Integer(-1),
            }],
            variadic_params: None,
        });
        Lowered {
            signed: false,
            value: LlvmValue {
                code,
                ty: LlvmType::Void,
                reg: None,
                in_reg: true,
            },
        }
    }

    fn write_stderr(&mut self, code: &mut Vec<Instruction>, aggregate: TypedValue) {
        let pointer = self.allocate();
        let length = self.allocate();
        code.push(Instruction::ExtractValue {
            target: pointer,
            aggregate: aggregate.clone(),
            index: 0,
        });
        code.push(Instruction::ExtractValue {
            target: length,
            aggregate,
            index: 1,
        });
        code.push(Instruction::Call {
            target: None,
            func: IrValue::Global("__mlc_write_stderr".into()),
            return_type: LlvmType::Void,
            args: vec![
                TypedValue {
                    ty: LlvmType::Ptr,
                    value: IrValue::Reg(pointer),
                },
                TypedValue {
                    ty: LlvmType::Int(64),
                    value: IrValue::Reg(length),
                },
            ],
            variadic_params: None,
        });
    }

    pub(in crate::expr) fn todo(
        &mut self,
        argument: &Expression,
        expected: Option<TypeIndex>,
    ) -> Lowered {
        let Expression::InitListE(InitialList::String { value: message }, ..) = argument else {
            unreachable!()
        };
        let mut bytes = message.as_bytes().to_vec();
        bytes.push(0);
        let name = self.strings.name(&bytes);
        let ty = expected
            .map(|t| IrGenerator::type_lowering(t, self.symbols))
            .unwrap_or(LlvmType::Int(32));
        let slot = self.allocate();
        Lowered {
            signed: false,
            value: LlvmValue {
                ty: ty.clone(),
                reg: Some(slot),
                in_reg: false,
                code: vec![
                    Instruction::StringConstant {
                        name: name.clone(),
                        bytes,
                    },
                    Instruction::Call {
                        target: None,
                        func: IrValue::Global("puts".into()),
                        return_type: LlvmType::Int(32),
                        args: vec![TypedValue {
                            ty: LlvmType::Ptr,
                            value: IrValue::Global(name),
                        }],
                        variadic_params: None,
                    },
                    Instruction::Call {
                        target: None,
                        func: IrValue::Global("exit".into()),
                        return_type: LlvmType::Void,
                        args: vec![TypedValue {
                            ty: LlvmType::Int(32),
                            value: IrValue::Integer(-1),
                        }],
                        variadic_params: None,
                    },
                    Instruction::Alloca {
                        target: slot,
                        ty: ty.clone(),
                        count: None,
                        align: None,
                    },
                    Instruction::Store {
                        pointer: IrValue::Reg(slot),
                        value: TypedValue {
                            ty,
                            value: IrValue::ZeroInitializer,
                        },
                        align: None,
                    },
                ],
            },
        }
    }
}
