use super::*;

impl GlobalInitializers {
    pub(in crate::ast) fn push(&mut self, variable: &Variable, initializer: OperandInput) {
        let span = variable.declaration_span;
        let target = self.body.append_operand(OperandInput {
            source: OperandSource::Result {
                value: ExprResult::Global {
                    id: variable.into(),
                    span,
                },
                span,
            },
            target: None,
            transfer: None,
        });
        let value = self.body.append_operand(initializer);
        self.assignments.push((target, value));
    }
}
