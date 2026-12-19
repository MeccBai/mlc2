use super::*;

impl GlobalInitializers {
    pub(in crate::ast) fn push(&mut self, variable: &Binding, initializer: OperandInput) {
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
        self.body.statements.append(&mut self.body.pending);
        self.body.statements.push(Stmt::Assign {
            left: target,
            right: value,
            target_type: variable.var_type,
        });
    }
}
