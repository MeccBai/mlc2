use super::*;

impl Expander<'_> {
    pub(super) fn concurrency(
        &mut self,
        op: Intrinsic,
        args: impl Iterator<Item = Lowered>,
    ) -> Lowered {
        use crate::ast::builtins::AtomicInstruction;
        let mut code = Vec::new();
        let Intrinsic::Atomic { op, bits, signed } = op else {
            unreachable!()
        };
        let mut values = args.map(|mut arg| {
            let value = self.load(&mut arg.value);
            code.extend(arg.value.code);
            value
        });
        let pointer = values.next().unwrap();
        let values = values.collect();
        let store = matches!(op, AtomicInstruction::Store(_));
        let ty = if store {
            LlvmType::Void
        } else {
            LlvmType::Int(bits)
        };
        let target = (!store).then(|| self.allocate());
        code.push(Instruction::Atomic {
            op,
            bits,
            target,
            pointer,
            values,
        });
        Lowered {
            signed: !store && signed,
            value: LlvmValue {
                code,
                ty,
                reg: target,
                in_reg: true,
            },
        }
    }
}
