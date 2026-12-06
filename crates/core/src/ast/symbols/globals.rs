use super::SymbolTable;
use crate::ast::statement::Variable;
use std::rc::Rc;

impl SymbolTable {
    pub(in crate::ast) fn owns_global(&self, variable: &Rc<Variable>) -> bool {
        let local_name = variable.name.rsplit("::").next().unwrap_or(&variable.name);
        self.globals
            .get(&variable.name)
            .or_else(|| self.globals.get(local_name))
            .is_some_and(|(_, global)| Rc::ptr_eq(global, variable))
    }

    pub fn ordered_globals(&self) -> Vec<&Rc<Variable>> {
        let mut globals: Vec<_> = self.globals.iter().collect();
        globals.sort_by_key(|(name, (order, _))| (*order, *name));
        globals
            .into_iter()
            .map(|(_, (_, variable))| variable)
            .collect()
    }
}
