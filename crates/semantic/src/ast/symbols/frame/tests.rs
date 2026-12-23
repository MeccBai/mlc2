use super::*;
use crate::ast::Config;
use crate::ast::{symbols::SymbolTable, types::base_type::DataType};
use crate::diagnostic::error::ErrorHandle;
use crate::diagnostic::warning::WarningHandle;

#[test]
fn shared_binding_counts_reads_from_each_worker() {
    let shared = variable("shared");
    std::thread::scope(|scope| {
        for _ in 0..4 {
            let binding = Arc::clone(&shared);
            scope.spawn(move || {
                for _ in 0..128 {
                    binding.usage.increment();
                }
            });
        }
    });
    assert_eq!(shared.usage.get(), 512);
}

fn variable(name: &str) -> Arc<Binding> {
    Arc::new(Binding {
        constant: Default::default(),
        usage: Default::default(),
        declaration_span: (0..0).into(),
        name: name.into(),
        var_type: SymbolTable::new().get_base(DataType::Integer, 32, true),
    })
}

#[test]
fn shadowing_is_rejected_and_existing_binding_survives() {
    let mut config = Config::new(
        crate::ast::config::FileId::new(1),
        Vec::new(),
        String::new(),
        String::new(),
        ErrorHandle::new("test".into()),
        WarningHandle::new("test".into()),
    );
    let span = (3..8).into();
    let mut context = StatementContext::new(EnumBool::False(FuncIndex::empty()));
    let outer = variable("value");
    assert!(context.declare(&mut config, Arc::clone(&outer), span));
    context.push_frame();
    let inner = variable("value");
    assert!(!context.declare(&mut config, Arc::clone(&inner), span));
    let ast_reference = Arc::clone(context.lookup("value").unwrap());
    assert!(Arc::ptr_eq(&ast_reference, &outer));
    assert!(config.is_poisoned());
    assert_eq!(config.error_handle().errors.len(), 1);
    let exited = context.pop_frame().unwrap();
    assert!(Arc::ptr_eq(context.lookup("value").unwrap(), &outer));
    drop(exited);
    assert_eq!(ast_reference.name, "value");
    assert!(context.pop_frame().is_none());
}

#[test]
fn lookup_includes_receiver_generics_and_parameters_and_blocks_shadowing() {
    let mut config = Config::new(
        crate::ast::config::FileId::new(1),
        Vec::new(),
        String::new(),
        String::new(),
        ErrorHandle::new("test".into()),
        WarningHandle::new("test".into()),
    );
    let mut context = StatementContext::new(EnumBool::False(FuncIndex::empty()));
    let span = (0..1).into();
    assert!(context.insert_self(&mut config, variable("self"), span));
    assert!(context.insert_generic_parameter(
        &mut config,
        "generic".into(),
        GenericIndex::empty(),
        span
    ));
    assert!(context.insert_parameter(&mut config, variable("argument"), span));
    assert!(context.declare(&mut config, variable("local"), span));
    context.push_frame();
    for name in ["self", "generic", "argument", "local"] {
        assert!(context.resolve(name).is_some());
    }
    assert!(!context.declare(&mut config, variable("argument"), span));
    assert!(context.frames().last().unwrap().locals().is_empty());
}

#[test]
fn duplicate_does_not_replace_binding_or_change_cleanup_order() {
    let mut frame = ScopeFrame::new();
    let first = variable("first");
    frame.declare(Arc::clone(&first)).unwrap();
    frame.declare(variable("second")).unwrap();
    let existing = frame.declare(variable("first")).unwrap_err();
    assert!(Arc::ptr_eq(&existing, &first));
    assert_eq!(frame.locals().len(), 2);
    assert_eq!(
        frame
            .cleanup_order()
            .map(|v| v.name.as_str())
            .collect::<Vec<_>>(),
        vec!["second", "first"]
    );
}
#[test]
fn scope_stack_retains_nearest_loop_and_restores_parent() {
    use super::SupperScopeType;
    let mut context = super::StatementContext::new(crate::ast::symbols::EnumBool::False(
        crate::ast::arena::FuncIndex::empty(),
    ));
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
    let item = variable("item");
    child.bind_environment("item".to_owned(), item.clone());
    let scope: &mut dyn StatementScope = &mut child;
    scope.push_scope(SupperScopeType::While);
    assert_eq!(scope.loop_scope(), Some((1, SupperScopeType::While)));
    assert!(Arc::ptr_eq(scope.environment("item").unwrap(), &item));
    assert_eq!(view.loop_scope(), None);
    assert!(!view.in_environment());
    assert!(view.environment("item").is_none());
}
