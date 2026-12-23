//! Semantic worker snapshots and rollback at the module barrier.
use super::{InstanceProvider, PackageSymbolTable};
use crate::ast::{
    config::{Config, FileId},
    function::instantiate::{InstanceIndex, InstanceKey},
};
pub type Workers = mlc_instance::InstanceWorkers;
pub(crate) type Request = mlc_instance::InstanceRequest;
pub(crate) fn claim(
    symbols: &dyn InstanceProvider,
    key: &InstanceKey,
    config: &mut Config,
) -> Request {
    let request = symbols.request_instance(key);
    if matches!(request, Request::Failed) {
        config.propagate_poison();
    }
    request
}
impl mlc_instance::Batch for PackageSymbolTable {
    fn fork(&self) -> Self {
        self.worker_view()
    }
    fn worker_batch(&self) -> Self {
        let mut batch = self.worker_view();
        batch.claims = Some(Workers::new(
            self.file(FileId::TYPES).unwrap().types.pool.checkpoint(),
        ));
        for file in batch.arenas.values_mut() {
            file.functions.begin_workers();
            file.interfaces.begin_workers();
            file.types.begin_workers();
            file.generics.parameters.begin_workers();
            file.generics.units.begin_workers();
        }
        batch
    }
    fn join_worker(&mut self, mut view: Self) {
        self.completed_instances
            .append(&mut view.completed_instances);
        for (id, table) in view.package.arenas.into_files() {
            let dest = &mut self.file_mut(id).unwrap().instances;
            dest.join(table.instances);
        }
    }
    fn commit_workers(&mut self, mut batch: Self) -> bool {
        let workers = batch.claims.take().unwrap();
        if let Some(checkpoint) = workers.retry_from() {
            let pool = self
                .file(FileId::TYPES)
                .unwrap()
                .types
                .pool
                .prefix(checkpoint);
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
        for (id, view) in batch.package.arenas.into_files() {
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
            file.instances.commit(view.instances);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::types::CompileType;
    use mlc_instance::Batch;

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
        batch.claims.as_ref().unwrap().request_retry();
        assert!(!package.commit_workers(batch));
        assert!(!package.file(file).unwrap().types.contains(temporary));
    }
}
