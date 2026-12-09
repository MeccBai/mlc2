use mlc_core::{
    ast::{
        self, FuncIndex,
        arena::InterfaceIndex,
        function::{FuncBody, Interface},
        linear::{ExprIdent, ExprInst, VariableId},
        symbols::PackageSymbolTable,
    },
    diagnostic::ice::ice,
};

pub struct InterpreterContext {
    actives: Vec<ExprIdent>,
}

impl InterpreterContext {
    pub fn new() -> Self {
        InterpreterContext {
            actives: Vec::new(),
        }
    }
}
