use super::SymbolTable;
use crate::ast::statement::Binding;
use std::sync::Arc;

impl SymbolTable {
    pub(in crate::ast) fn owns_global(&self, variable: &Arc<Binding>) -> bool {
        let local_name = variable.name.rsplit("::").next().unwrap_or(&variable.name);
        self.globals
            .get(&variable.name)
            .or_else(|| self.globals.get(local_name))
            .is_some_and(|(_, global)| Arc::ptr_eq(global, variable))
    }

    pub fn ordered_globals(&self) -> Vec<&Arc<Binding>> {
        let mut globals: Vec<_> = self.globals.iter().collect();
        globals.sort_by_key(|(name, (order, _))| (*order, *name));
        globals
            .into_iter()
            .map(|(_, (_, variable))| variable)
            .collect()
    }
}
