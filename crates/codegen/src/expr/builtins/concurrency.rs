use super::*;

impl Expander<'_> {
    pub(super) fn concurrency(
        &mut self,
        op: Intrinsic,
        args: impl Iterator<Item = Lowered>,
    ) -> Lowered {
        use crate::ast::builtins::AtomicInstruction;
        let mut code = Vec::new();
        let args: Vec<_> = args
            .map(|mut arg| {
                let value = self.load(&mut arg.value);
                code.extend(arg.value.code);
                TypedValue {
                    ty: arg.value.ty,
                    value,
                }
            })
            .collect();
        let (ty, signed) = match op {
            Intrinsic::Atomic {
                op: AtomicInstruction::Store(_),
                ..
            }
            | Intrinsic::ThreadWait => (LlvmType::Void, false),
            Intrinsic::Atomic { bits, signed, .. } => (LlvmType::Int(bits), signed),
            Intrinsic::ThreadStart => (LlvmType::Int(64), false),
            Intrinsic::ThreadCancelled => (LlvmType::Int(1), false),
            _ => unreachable!(),
        };
        let target = (ty != LlvmType::Void).then(|| self.allocate());
        if let Intrinsic::Atomic { op, bits, .. } = op {
            let mut values = args.into_iter().map(|a| a.value);
            code.push(Instruction::Atomic {
                op,
                bits,
                target,
                pointer: values.next().unwrap(),
                values: values.collect(),
            });
        } else {
            let name = match op {
                Intrinsic::ThreadStart => "__mlc_thread_start",
                Intrinsic::ThreadWait => "__mlc_thread_wait",
                Intrinsic::ThreadCancelled => "__mlc_thread_cancelled",
                _ => unreachable!(),
            };
            code.push(Instruction::Call {
                target,
                func: IrValue::Global(name.into()),
                return_type: ty.clone(),
                args,
                variadic_params: None,
            });
        }
        Lowered {
            signed,
            value: LlvmValue {
                code,
                ty,
                reg: target,
                in_reg: true,
            },
        }
    }
}
