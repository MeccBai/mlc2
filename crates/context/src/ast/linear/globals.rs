use super::*;

impl GlobalInitializers {
    pub fn push(&mut self, variable: &Binding, initializer: OperandInput) {
        self.body.initialize_global(variable.into(), initializer);
    }
}
