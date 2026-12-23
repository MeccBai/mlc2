use mlc_core::binding::Binding;
use std::{collections::HashMap, sync::Arc};

/// One lexical scope. Declaration order is retained for future cleanup lowering.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ScopeFrame {
    names: HashMap<String, Arc<Binding>>,
    locals: Vec<Arc<Binding>>,
}

impl ScopeFrame {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reject duplicate names in this scope without replacing the first binding.
    pub fn declare(&mut self, variable: Arc<Binding>) -> Result<(), Arc<Binding>> {
        if let Some(existing) = self.names.get(&variable.name) {
            return Err(Arc::clone(existing));
        }
        self.names
            .insert(variable.name.clone(), Arc::clone(&variable));
        self.locals.push(variable);
        Ok(())
    }

    pub fn lookup(&self, name: &str) -> Option<&Arc<Binding>> {
        self.names.get(name)
    }

    pub fn locals(&self) -> &[Arc<Binding>] {
        &self.locals
    }

    /// Compile-time cleanup candidates, not Rust Arc destruction or runtime drops.
    pub fn cleanup_order(&self) -> impl DoubleEndedIterator<Item = &Arc<Binding>> {
        self.locals.iter().rev()
    }
}
