use crate::signature::{InstanceIndex, InstanceKey};
use mlc_core::{FuncIndex, InterfaceIndex};
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub struct InstanceTable<F, I> {
    pub keys: HashMap<InstanceKey, InstanceIndex>,
    pub functions: HashMap<FuncIndex, F>,
    pub interfaces: HashMap<InterfaceIndex, I>,
}
impl<F, I> Default for InstanceTable<F, I> {
    fn default() -> Self {
        Self {
            keys: HashMap::new(),
            functions: HashMap::new(),
            interfaces: HashMap::new(),
        }
    }
}
impl<F, I> InstanceTable<F, I> {
    /// A published identity in this file takes precedence over the shared claims.
    pub fn request(
        &self,
        file: mlc_core::FileId,
        key: &InstanceKey,
        workers: Option<&InstanceWorkers>,
    ) -> InstanceRequest {
        if let Some(&id) = self.keys.get(key) {
            return crate::Request::Use(id);
        }
        match workers {
            Some(pool) => pool.request((file, key.clone())),
            None => crate::Request::Build(None),
        }
    }
    /// Workers inherit identities and publish only newly built bodies.
    pub fn worker(&self) -> Self {
        Self {
            keys: self.keys.clone(),
            ..Self::default()
        }
    }
    pub fn join(&mut self, worker: Self) {
        for (key, value) in worker.keys {
            if let Some(old) = self.keys.insert(key, value) {
                assert_eq!(old, value);
            }
        }
        self.functions.extend(worker.functions);
        self.interfaces.extend(worker.interfaces);
    }
    pub fn commit(&mut self, batch: Self) {
        self.keys = batch.keys;
        self.functions.extend(batch.functions);
        self.interfaces.extend(batch.interfaces);
    }
}

type LocalKey = (mlc_core::FileId, InstanceKey);
pub type InstanceWorkers = crate::Workers<LocalKey, InstanceIndex>;
pub type InstanceRequest = crate::Request<LocalKey, InstanceIndex>;
