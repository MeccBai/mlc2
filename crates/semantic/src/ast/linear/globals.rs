use super::*;

impl GlobalInitializers {
    pub(in crate::ast) fn push(&mut self, variable: &Binding, initializer: OperandInput) {
        self.body.initialize_global(variable.into(), initializer);
    }
}
