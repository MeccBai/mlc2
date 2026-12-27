use super::*;
use crate::target::{InstanceOrder, TargetSymbols};
use mlc_core::arena::Index;
use mlc_instance::Batch;
use mlc_instance::signature::Template;

#[test]
fn type_only_changes_survive_sparse_commit_and_a_read_only_round() {
    let mut package = TargetSymbols::<Model>::new();
    let id = FileId::from_target(0);
    package.register(id).unwrap();
    let mut batch = package.worker_batch();
    let mut worker = batch.fork();
    let ty = worker
        .file_mut(id)
        .unwrap()
        .types
        .insert_instance("only".into(), CompileType::TypePack(vec![]));
    assert!(batch.file(id).unwrap().types.contains(ty));
    batch.join_worker(&mut worker);
    drop(worker);
    assert!(package.commit_workers(batch));
    let batch = package.worker_batch();
    assert!(package.commit_workers(batch));
    assert!(package.file(id).unwrap().types.contains(ty));
}

impl InstanceOrder<Model> for FuncIndex {
    fn sort_key(&self, _: &TargetSymbols<Model>) -> (usize, String) {
        (self.file_id().index(), self.raw().to_string())
    }
}

#[test]
fn export_during_body_analysis_commits_files_and_shared_instances_together() {
    use crate::resolution::InstanceProvider;
    use mlc_instance::Request;
    let mut package = TargetSymbols::<Model>::new();
    let old = FileId::from_target(0);
    let new = FileId::from_target(1);
    package.register(old).unwrap();
    let first = FuncIndex::new(old, 0);
    let second = FuncIndex::new(old, 1);
    let file = package.file_mut(old).unwrap();
    file.edit().store_function(first, 7);
    file.edit().initializers().as_mut().unwrap().push(9);
    let mut batch = package.worker_batch();
    let mut body = batch.fork();
    batch.register(new).unwrap();
    batch.set_imports(new, [old]);
    let ty = batch
        .file_mut(new)
        .unwrap()
        .types
        .insert("view".into(), CompileType::TypePack(vec![]));
    assert!(body.file(new).is_none());
    assert_eq!(body.get_type(ty), &CompileType::TypePack(vec![]));
    let key = InstanceKey {
        template: Template::Function(first),
        types: vec![ty],
        constants: vec![],
    };
    let Request::Build(Some(lease)) = body.resolve_context(old).request_instance(&key) else {
        panic!()
    };
    let instance = InstanceIndex::Function(second);
    lease.publish(instance);
    let file = body.file_mut(old).unwrap();
    file.edit().register_instance(key.clone(), instance);
    file.edit().store_function(second, 8);
    lease.complete(instance);
    assert!(
        matches!(batch.resolve_context(old).request_instance(&key), Request::Use(id) if id == instance)
    );
    batch.join_worker(&mut body);
    drop(body);
    assert!(package.commit_workers(batch));
    assert_eq!(
        package.file(new).unwrap().types.get(ty),
        &CompileType::TypePack(vec![])
    );
    assert_eq!(
        package.resolve_scope(new),
        crate::ResolveScope::new(new, [old])
    );
    let view = package.file(old).unwrap().view();
    assert_eq!(view.function_instance(first), Some(&7));
    assert_eq!(view.function_instance(second), Some(&8));
    assert_eq!(view.initializers().as_ref().unwrap(), &[9]);
    assert_eq!(view.instance_key(&key), Some(&instance));
}

#[test]
fn retry_discards_concurrent_exports_and_structural_types() {
    let mut package = TargetSymbols::<Model>::new();
    let new = FileId::from_target(0);
    let mut batch = package.worker_batch();
    batch.register(new).unwrap();
    let ty = batch
        .file_mut(new)
        .unwrap()
        .types
        .insert("temporary".into(), CompileType::TypePack(vec![]));
    batch.retry_workers();
    assert!(!package.commit_workers(batch));
    assert!(package.file(new).is_none());
    assert!(!package.file(FileId::TYPES).unwrap().types.contains(ty));
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Model;
impl crate::FileConfig for Model {
    fn file_id(&self) -> FileId {
        FileId::from_target(0)
    }
    fn symbol_prefix(&self) -> String {
        String::new()
    }
}

// Templates are shared, and must not require Clone or Default.
#[derive(Debug, PartialEq)]
struct Body;
impl TableModel for Model {
    type Config = Self;
    type Callable = FuncIndex;
    type FuncBody = usize;
    type Interface = ();
    type TemplateBody = Body;
    type Specializations = ();
    type Initializers = Vec<usize>;
}

#[test]
fn worker_inherits_frozen_templates_and_keys_but_not_completed_bodies() {
    let mut file = SymbolTable::<Model>::new();
    let id = FuncIndex::new(file.view().file_id(), 0);
    let key = InstanceKey {
        template: Template::Function(id),
        types: vec![],
        constants: vec![],
    };
    let template = Arc::new(Body);
    file.edit().store_function_template(id, template.clone());
    file.freeze_declarations();
    file.edit()
        .register_instance(key.clone(), InstanceIndex::Function(id));
    file.edit().store_function(id, 1);
    file.edit().initializers().as_mut().unwrap().push(3);

    let mut worker = file.worker_view();
    assert!(Arc::ptr_eq(
        worker.view().function_template(&id).unwrap(),
        &template
    ));
    assert_eq!(
        worker.view().instance_key(&key),
        Some(&InstanceIndex::Function(id))
    );
    assert_eq!(worker.view().function_instance(id), None);
    assert!(worker.view().initializers().as_ref().unwrap().is_empty());
    worker.edit().store_function(id, 2);
    assert_eq!(file.view().function_instance(id), Some(&1));
}

#[test]
#[should_panic(expected = "cannot modify frozen declaration metadata")]
fn file_edit_preserves_the_declaration_barrier() {
    let mut file = SymbolTable::<Model>::new();
    file.freeze_declarations();
    file.edit().declare_functions();
}

#[test]
fn scoped_queries_use_the_current_file_even_with_identical_local_names() {
    use crate::{
        resolution::{SymbolLookup, SymbolStorage},
        target::TargetSymbols,
    };
    let mut package = TargetSymbols::<Model>::new();
    let files = [FileId::from_target(0), FileId::from_target(1)];
    for (i, file) in files.into_iter().enumerate() {
        package.register(file).unwrap();
        let mut scope = package.resolve_context(file);
        let storage: &mut dyn SymbolStorage<Model> = &mut scope;
        let ty = if i == 0 {
            CompileType::Str
        } else {
            CompileType::TypePack(vec![])
        };
        storage.edit_symbols().insert_type("Local".into(), ty);
    }
    for (i, file) in files.into_iter().enumerate() {
        let scope = package.resolve_context(file);
        let lookup: &dyn SymbolLookup<Model> = &scope;
        let id = lookup.named_type(&Model, "Local").unwrap();
        assert_eq!(matches!(lookup.get_type(id), CompileType::Str), i == 0);
    }
}
