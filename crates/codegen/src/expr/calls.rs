use super::*;

use crate::func::LlvmFunc;

impl Expander<'_> {
    pub(super) fn emit_call(
        &mut self,
        func: LlvmFunc,
        returns: Option<TypeIndex>,
        values: &[LlvmValue],
        indirect: Option<(LlvmValue, IrValue)>,
        pipeline: bool,
        destination: Option<Destination<'_>>,
    ) -> Lowered {
        let (next, mut value) = func.call_values_into(self.next, values, self.symbols, destination);
        if let Some((pointer, target)) = indirect {
            let index = value
                .code
                .iter()
                .rposition(|instruction| matches!(instruction, Instruction::MappedCall { .. }))
                .unwrap_or_else(|| fail("Missing mapped indirect call"));
            let Instruction::MappedCall {
                func,
                target: result,
                args,
            } = value.code.remove(index)
            else {
                unreachable!()
            };
            value.code.insert(
                index,
                Instruction::IndirectCall {
                    func,
                    callee: target,
                    target: result,
                    args,
                },
            );
            let mut code = pointer.code;
            code.append(&mut value.code);
            value.code = code;
        }
        let step_into = !pipeline && !func.name().contains("__mlc_macro_");
        let source_span = self.current_span;
        if let Some(index) = value.code.iter().rposition(|instruction| {
            matches!(
                instruction,
                Instruction::MappedCall { .. } | Instruction::IndirectCall { .. }
            )
        }) {
            value.code.insert(
                index,
                Instruction::Location {
                    span: source_span,
                    step_into,
                },
            );
            value.code.push(Instruction::Location {
                span: source_span,
                step_into: true,
            });
        }
        self.next = next;
        Lowered {
            value,
            signed: returns.is_some_and(|ty| self.signed(ty)),
        }
    }
}
