use super::PackageSymbolTable;
use mlc_core::FileId;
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
        batch.retry_workers();
        assert!(!package.commit_workers(batch));
        assert!(!package.file(file).unwrap().types.contains(temporary));
    }
}
