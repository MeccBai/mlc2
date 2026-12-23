use super::*;
use mlc_core::{CompileType, FileId, arena::Index};

#[test]
fn scope_stack_retains_nearest_loop_and_restores_parent() {
    let mut context = StatementContext::new(EnumBool::False(FuncIndex::empty()));
    assert_eq!(context.flow.current_scope, (0, SupperScopeType::Function));
    assert_eq!(context.loop_scope(), None);
    context.push_scope(SupperScopeType::For);
    let outer = context.flow.current_scope;
    context.push_scope(SupperScopeType::If);
    context.push_frame();
    assert_eq!(context.loop_scope(), Some(outer));
    context.push_scope(SupperScopeType::While);
    let inner = context.flow.current_scope;
    context.push_scope(SupperScopeType::Match);
    assert_eq!(context.loop_scope(), Some(inner));
    context.pop_frame();
    context.pop_frame();
    assert_eq!(context.loop_scope(), Some(outer));
    context.pop_frame();
    context.pop_frame();
    context.pop_frame();
    assert_eq!(context.flow.current_scope, (0, SupperScopeType::Function));
    assert_eq!(context.loop_scope(), None);
    assert!(context.pop_frame().is_none());
}

#[test]
fn nested_body_forks_scope_and_environment_without_mutating_parent() {
    let parent = StatementContext::new(EnumBool::False(FuncIndex::empty()));
    let view: &dyn StatementView = &parent;
    let mut child = StatementContext::fork_from(Some(view));
    assert!(child.enter_environment());
    assert!(!child.enter_environment());
    let (types, _) = crate::TypeArena::new();
    let item = Arc::new(Binding {
        constant: Default::default(),
        usage: Default::default(),
        declaration_span: (0..1).into(),
        name: "item".into(),
        var_type: types.get_by_name(&"i32".into()).unwrap(),
    });
    child.bind_environment("item".to_owned(), item.clone());
    let scope: &mut dyn StatementScope = &mut child;
    scope.push_scope(SupperScopeType::While);
    assert_eq!(scope.loop_scope(), Some((1, SupperScopeType::While)));
    assert!(Arc::ptr_eq(scope.environment("item").unwrap(), &item));
    assert_eq!(view.loop_scope(), None);
    assert!(!view.in_environment());
    assert!(view.environment("item").is_none());
}

#[test]
fn symbolic_and_concrete_bindings_resolve_with_only_type_storage() {
    let (mut arena, _) = crate::TypeArena::new();
    let mut parent = StatementContext::new(EnumBool::False(FuncIndex::empty()));
    let id = GenericIndex::new(FileId::from_target(0), 0);
    parent.generic_parameters.insert("T".into(), id);
    let view: &dyn StatementView = &parent;
    let symbolic = view.resolve_generic("T", &mut arena).unwrap();
    assert_eq!(arena.get(symbolic), &CompileType::Generic(id));
    let mut child = view.fork();
    let concrete = arena.get_by_name(&"i32".into()).unwrap();
    child.bind_generic_type("T", concrete);
    assert_eq!(child.resolve_generic("T", &mut arena), Some(concrete));
    assert_eq!(view.resolve_generic("T", &mut arena), Some(symbolic));
    assert_eq!(view.resolve_generic("unknown", &mut arena), None);
}
