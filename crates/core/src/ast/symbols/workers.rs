//! A worker owns its resolution scope and instance bodies. Only complete
//! signatures and type slots are shared before the module barrier.
use super::{
    PackageSymbolTable, Resolution,
    active::{Active, Claim, Lease},
};
use crate::ast::{
    config::{Config, FileId},
    function::instantiate::{InstanceIndex, InstanceKey},
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

type Key = (FileId, InstanceKey);
#[derive(Clone, Debug, Default)]
pub struct Workers {
    checkpoint: usize,
    active: Active<Key, InstanceIndex>,
    retry: Arc<AtomicBool>,
}

pub(crate) enum Request {
    Build(Option<Lease<Key, InstanceIndex>>),
    Use(InstanceIndex),
    Failed,
}

impl Request {
    pub(crate) fn claim(symbols: &dyn Resolution, key: &InstanceKey, config: &mut Config) -> Self {
        if let Some(&index) = symbols.local().instances.keys.get(key) {
            return Self::Use(index);
        }
        let Some(workers) = symbols.workers() else {
            return Self::Build(None);
        };
        let key = (symbols.local().types.file_id(), key.clone());
        match workers.active.signature(key) {
            Claim::Owner(lease) => Self::Build(Some(lease)),
            Claim::Ready(index) | Claim::Recursive(Some(index)) => Self::Use(index),
            Claim::Recursive(None) => {
                // A cycle reached an unpublished layout. Discard this round
                // and let the single resolution chain diagnose the exact edge.
                workers.retry.store(true, Ordering::Relaxed);
                config.propagate_poison();
                Self::Failed
            }
            Claim::Failed => {
                config.propagate_poison();
                Self::Failed
            }
        }
    }
}

impl PackageSymbolTable {
    pub(crate) fn worker_batch(&self) -> Self {
        let mut batch = self.worker_view();
        batch.claims = Some(Workers {
            checkpoint: self.file(FileId::TYPES).unwrap().types.pool.checkpoint(),
            ..Default::default()
        });
        for file in batch.arenas.values_mut() {
            file.functions.begin_workers();
            file.interfaces.begin_workers();
            file.types.begin_workers();
            file.generics.parameters.begin_workers();
            file.generics.units.begin_workers();
        }
        batch
    }
    pub(crate) fn join_worker(&mut self, mut view: Self) {
        self.completed_instances
            .append(&mut view.completed_instances);
        for (id, table) in view.arenas.into_files() {
            let dest = &mut self.file_mut(id).unwrap().instances;
            for (key, value) in table.instances.keys {
                if let Some(old) = dest.keys.insert(key, value) {
                    assert_eq!(old, value);
                }
            }
            dest.functions.extend(table.instances.functions);
            dest.interfaces.extend(table.instances.interfaces);
        }
    }
    pub(crate) fn commit_workers(&mut self, mut batch: Self) -> bool {
        let workers = batch.claims.take().unwrap();
        if workers.retry.load(Ordering::Relaxed) {
            let pool = self
                .file(FileId::TYPES)
                .unwrap()
                .types
                .pool
                .prefix(workers.checkpoint);
            for file in self.arenas.values_mut() {
                file.types.pool = pool.clone();
            }
            return false;
        }
        let mut completed = batch.take_completed_instances();
        completed.sort_by_cached_key(|node| {
            use crate::ast::linear::Callable;
            let name = match node {
                Callable::Function(id) => &batch.get_function(*id, false).name,
                Callable::Interface(id) => &batch.get_interface(*id, false).name,
            };
            (node.file().index(), name.clone())
        });
        self.completed_instances.extend(completed);
        for (id, view) in batch.arenas.into_files() {
            let file = self.file_mut(id).unwrap();
            file.functions = view.functions;
            file.interfaces = view.interfaces;
            file.types = view.types;
            file.generics.parameters = view.generics.parameters;
            file.generics.units = view.generics.units;
            file.functions.end_workers();
            file.interfaces.end_workers();
            file.types.end_workers();
            file.generics.parameters.end_workers();
            file.generics.units.end_workers();
            file.instances.keys = view.instances.keys;
            file.instances.functions.extend(view.instances.functions);
            file.instances.interfaces.extend(view.instances.interfaces);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::types::CompileType;

    #[test]
    fn retry_discards_types_interned_by_the_failed_round() {
        let mut package = PackageSymbolTable::new();
        let file = FileId::from_target(0);
        package.register(file).unwrap();
        let batch = package.worker_batch();
        let mut worker = batch.worker_view();
        let types = &mut worker.file_mut(file).unwrap().types;
        let base = types.insert("str".into(), CompileType::Str);
        let temporary = types.insert(
            "temporary".into(),
            CompileType::Qualified { base, immut: true },
        );
        assert!(package.file(file).unwrap().types.contains(temporary));
        drop(worker);
        batch
            .claims
            .as_ref()
            .unwrap()
            .retry
            .store(true, Ordering::Relaxed);
        assert!(!package.commit_workers(batch));
        assert!(!package.file(file).unwrap().types.contains(temporary));
    }
}
