use super::*;
use mlc_core::arena::Index;
use mlc_instance::signature::Template;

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
