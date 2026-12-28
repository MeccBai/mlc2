use super::*;
use crate::ast::ops::*;
use crate::ast::symbols::SymbolLookup;
use mlc_symbols::resolution::SymbolLookup as _;

#[test]
fn imported_capability_resolves_nested_result_in_its_definition_scope() {
    let mut package = PackageSymbolTable::new();
    let mut owner = ast(
        1,
        "owner",
        "export unit None {};
         export union Option<T> = T ? None;
         export generic Lazy(I,T) = interface I {func next($mut self)->Option<T>;};
         export func<I:Lazy<T>,T> consume(input:I) {}",
    );
    publish(&mut package, &mut owner);
    package.set_imports(FileId::new(2), [FileId::new(1)]);
    let mut caller = ast(
        2,
        "caller",
        "unit Option<T> {pub value:T;}
         export unit Source {}
         impl Source {
             api func next($mut self)->owner::Option<i32> {return 42;}
         }
         func main() {owner::consume(Source{}); owner::consume<Source,i32>(Source{});}",
    );
    analyze(&mut package, &mut caller);
    assert_eq!(
        package
            .file(FileId::new(1))
            .unwrap()
            .instances
            .functions
            .len(),
        1
    );
}

#[test]
fn imported_associated_calls_infer_and_share_explicit_instances() {
    let mut package = PackageSymbolTable::new();
    let mut owner = ast(
        1,
        "owner",
        "export unit Base {}; impl Base { api func<T> id(x:T)->T { return x; } }",
    );
    publish(&mut package, &mut owner);
    package.set_imports(FileId::new(2), [FileId::new(1)]);
    let mut caller = ast(
        2,
        "caller",
        "func main() { var x=owner::Base::id(1); var y=owner::Base::id<i32>(2); }",
    );
    analyze(&mut package, &mut caller);
    assert_eq!(
        package
            .file(FileId::new(1))
            .unwrap()
            .instances
            .interfaces
            .len(),
        1
    );
}

#[test]
fn imported_generic_calls_infer_arguments_and_share_explicit_instances() {
    let mut package = PackageSymbolTable::new();
    let mut owner = ast(1, "owner", "export func<T> id(x:T) -> T { return x; }");
    publish(&mut package, &mut owner);
    package.set_imports(FileId::new(2), [FileId::new(1)]);
    let mut caller = ast(
        2,
        "caller",
        "func main() { var x = owner::id(1); var y = owner::id<i32>(2); }",
    );
    analyze(&mut package, &mut caller);
    assert_eq!(
        package
            .file(FileId::new(1))
            .unwrap()
            .instances
            .functions
            .len(),
        1
    );
}

#[test]
fn definition_site_checks_type_visibility_before_resolving_method_calls() {
    let mut package = PackageSymbolTable::new();
    let mut provider = ast(
        1,
        "provider",
        "export const func<T> read(x:T)->i32{return x.get();}",
    );
    publish(&mut package, &mut provider);
    package.set_imports(FileId::new(2), [FileId::new(1)]);
    let mut caller = ast(
        2,
        "caller",
        "unit Local{}; func main(){const x=provider::read<Local>(Local{});}",
    );
    caller.analysis(&mut package);
    let diagnostics = format!("{:?}", caller.config.error_handle());
    assert!(
        diagnostics.contains("not visible") && diagnostics.contains("Local"),
        "{diagnostics}"
    );
}

#[test]
fn definition_site_hides_caller_methods_and_restores_normal_resolution() {
    let mut package = PackageSymbolTable::new();
    let mut provider = ast(1, "provider", "export unit Value{};");
    publish(&mut package, &mut provider);
    let mut caller = ast(
        2,
        "caller",
        "export unit P {}; impl P { api func get($self)->i32{return 42;} }",
    );
    publish(&mut package, &mut caller);
    let mut symbols = package.resolve_context(FileId::new(1));
    let ty = symbols
        .symbols_in(FileId::new(2))
        .type_by_name(&"caller::P".into())
        .unwrap();
    let lookup = |s: &dyn SymbolLookup| s.associated_interface(ty, "caller::P::get");
    assert!(lookup(&symbols).is_some());
    crate::ast::symbols::owner::definition_site(&mut symbols, [], |s| assert!(lookup(s).is_none()))
        .unwrap();
    assert!(lookup(&symbols).is_some());
}

#[test]
fn generic_body_checks_cross_file_method_visibility() {
    for (visibility, accepted) in [("api", true), ("pub", false)] {
        let mut package = PackageSymbolTable::new();
        let mut c = ast(
            2,
            "c",
            &format!(
                "export unit P {{ pub x:i32; }}; impl P {{ {visibility} func get($self) -> i32 {{ return self->x; }} }}"
            ),
        );
        publish(&mut package, &mut c);
        analyze(&mut package, &mut c);
        package.set_imports(FileId::new(1), [FileId::new(2)]);
        let mut b = ast(
            1,
            "b",
            "import c; export func<T> read(x:T) -> i32 { return x.get(); }",
        );
        publish(&mut package, &mut b);
        package.set_imports(FileId::new(3), [FileId::new(1), FileId::new(2)]);
        let mut a = ast(
            3,
            "a",
            "func main() { var p = c::P{1}; var x = b::read<c::P>(p); }",
        );
        a.analysis(&mut package);
        assert_eq!(
            !a.config.is_poisoned(),
            accepted,
            "{:?}",
            a.config.error_handle()
        );
    }
}

#[test]
fn exported_generic_instantiation_uses_definition_inner_and_arenas_once() {
    let mut package = PackageSymbolTable::new();
    let mut b = ast(
        1,
        "b",
        "unit Private<T> { pub value:T; }; export unit Box<T> { pub value:T; }; func<T> helper(x:T) -> T { return x; } export func<T> id(x:T) -> T { var p = Private<T>{x}; return helper<T>(p.value); }",
    );
    publish(&mut package, &mut b);
    for id in [2, 3] {
        package.set_imports(FileId::new(id), [FileId::new(1)]);
        let mut a = ast(
            id,
            &format!("a{id}"),
            "import b; func main() { var p = b::Box<i32>{1}; var x = b::id<i32>(p.value); }",
        );
        analyze(&mut package, &mut a);
    }
    let b = package.file(FileId::new(1)).unwrap();
    assert_eq!(
        b.instances.functions.len(),
        2,
        "id and its private helper are shared across callers"
    );
    assert!(b.types.get_by_name(&"b::Box<i32>".into()).is_some());
    assert!(b.types.get_by_name(&"b::Private<i32>".into()).is_some());
    assert!(
        package
            .file(FileId::new(2))
            .unwrap()
            .instances
            .functions
            .is_empty()
    );
    for instance in b.instances.functions.values() {
        assert_eq!(instance.symbol.file_id(), FileId::new(1));
        assert!(!instance.body.is_empty());
    }
}

#[test]
fn generic_body_uses_definition_imports_not_callers_imports() {
    let mut package = PackageSymbolTable::new();
    let mut c = ast(4, "c", "export func<T> id(x:T) -> T { return x; }");
    publish(&mut package, &mut c);
    package.set_imports(FileId::new(1), [FileId::new(4)]);
    let mut b = ast(
        1,
        "b",
        "import c; export func<T> id(x:T) -> T { return c::id<T>(x); }",
    );
    publish(&mut package, &mut b);
    package.set_imports(FileId::new(2), [FileId::new(1)]);
    let mut a = ast(2, "a", "import b; func main() { var x = b::id<i32>(1); }");
    analyze(&mut package, &mut a);
    assert_eq!(
        package
            .file(FileId::new(4))
            .unwrap()
            .instances
            .functions
            .len(),
        1
    );
    assert_eq!(
        package
            .file(FileId::new(1))
            .unwrap()
            .instances
            .functions
            .len(),
        1
    );
    assert!(
        package
            .lookup_in("c::id", &package.resolve_scope(FileId::new(2)))
            .is_none()
    );
}

#[test]
fn directly_instantiating_private_foreign_symbol_is_rejected() {
    let mut package = PackageSymbolTable::new();
    let mut b = ast(1, "b", "func<T> id(x:T) -> T { return x; }");
    publish(&mut package, &mut b);
    let template = package
        .file(FileId::new(1))
        .unwrap()
        .generics
        .functions
        .get_by_name(&"id".into())
        .unwrap();
    let mut a = ast(2, "a", "func main() {}");
    analyze(&mut package, &mut a);
    let mut view = ResolveContext::new(
        &mut package,
        ResolveScope::new(FileId::new(2), [FileId::new(1)]),
    );
    assert!(
        template
            .instantiation(
                &mut a.config,
                &Default::default(),
                &mut view,
                None,
                (0..1).into()
            )
            .is_empty()
    );
    assert!(a.config.error_handle().errors.contains(&ErrorInfo::new(
        CompileError::IllegalUse(IllegalUseError::PrivateInstantiation),
        (0..1).into()
    )));
    assert_eq!(view.scope().current, FileId::new(2));
}

#[test]
fn imported_generic_interfaces_instantiate_their_body_in_owner_arena() {
    let mut package = PackageSymbolTable::new();
    let mut b = ast(
        1,
        "b",
        "export unit P {}; impl P { api func<T> id(x:T) -> T { var y:T = x; return y; } }",
    );
    publish(&mut package, &mut b);
    package.set_imports(FileId::new(2), [FileId::new(1)]);
    let mut a = ast(2, "a", "func main() { var x = b::P::id<i32>(1); }");
    analyze(&mut package, &mut a);
    let instances = &package.file(FileId::new(1)).unwrap().instances.interfaces;
    assert_eq!(instances.len(), 1);
    let instance = instances.values().next().unwrap();
    assert_eq!(instance.symbol.file_id(), FileId::new(1));
    assert_eq!(instance.body.len(), 2);
}

#[test]
fn imported_associated_types_are_checked_across_arenas() {
    for (expected, accepted) in [("i32", true), ("bool", false)] {
        let mut package = PackageSymbolTable::new();
        let mut b = ast(
            1,
            "b",
            "export unit Box<T> { pub using Item = T; pub value:T; };
             impl Box<T> { api func get(self)->T {return self.value;} }",
        );
        publish(&mut package, &mut b);
        package.set_imports(FileId::new(2), [FileId::new(1)]);
        let mut a = ast(
            2,
            "a",
            &format!(
                "generic Readable(S)=interface S {{using Item; func get(self)->Item;}};
                 func<T:Readable> read(x:T) -> T::Item {{ return x.get(); }}
                 func main() {{ val x:{expected} = read(b::Box<i32>{{1}}); }}"
            ),
        );
        a.analysis(&mut package);
        assert_eq!(
            !a.config.is_poisoned(),
            accepted,
            "{:?}",
            a.config.error_handle()
        );
    }
}

#[test]
fn foreign_template_failure_restores_scope_and_reports_at_caller_span() {
    let mut package = PackageSymbolTable::new();
    let source = "export func<T> bad(x:T) -> T { return missing; }";
    let mut b = ast(1, "b", source);
    publish(&mut package, &mut b);
    let mut a = ast(2, "a", "func main() {}");
    analyze(&mut package, &mut a);
    let template = package
        .file(FileId::new(1))
        .unwrap()
        .generics
        .functions
        .get_by_name(&"bad".into())
        .unwrap();
    let generic = package.get_function(template, true).generic_map["T"];
    let concrete = package
        .file(FileId::new(2))
        .unwrap()
        .types
        .get_by_name(&"i32".into())
        .unwrap();
    let mut view = ResolveContext::new(
        &mut package,
        ResolveScope::new(FileId::new(2), [FileId::new(1)]),
    );
    let span = (0..1).into();
    let bindings = std::collections::HashMap::from([(generic, concrete)]);
    assert!(
        template
            .instantiation(&mut a.config, &bindings, &mut view, None, span)
            .is_empty()
    );
    assert_eq!(view.scope().current, FileId::new(2));
    let (error, trace) = a.config.error_handle().first_trace().unwrap();
    assert_eq!(
        error,
        CompileError::Resolve(crate::diagnostic::error::ResolveError::UnknownVariable)
    );
    assert_eq!(trace[0], ("a.mml".into(), span));
    assert_eq!(trace[1].0, "b.mml");
    assert_eq!(&source[trace[1].1.start..trace[1].1.end], "missing");
    assert!(
        !view.file_config(FileId::new(1)).unwrap().is_poisoned(),
        "one failed instance must not poison its definition"
    );
}

#[test]
fn failed_foreign_instance_is_not_reused_as_a_valid_cached_symbol() {
    let mut package = PackageSymbolTable::new();
    let mut b = ast(1, "b", "export func<T> bad(x:T) -> T { return missing; }");
    publish(&mut package, &mut b);
    for id in [2, 3] {
        package.set_imports(FileId::new(id), [FileId::new(1)]);
        let mut a = ast(
            id,
            &format!("a{id}"),
            "func main() { var x = b::bad<i32>(1); }",
        );
        a.analysis(&mut package);
        assert!(a.config.is_poisoned());
        let b = package.file(FileId::new(1)).unwrap();
        assert!(b.functions.get_by_name(&"bad<i32>".into()).is_none());
        assert!(b.instances.functions.is_empty());
    }
}

#[test]
fn foreign_recursive_function_reuses_active_owner_instance() {
    let mut package = PackageSymbolTable::new();
    let mut b = ast(
        1,
        "b",
        "export func<T> recur(x:T) -> T { return recur<T>(x); }",
    );
    publish(&mut package, &mut b);
    package.set_imports(FileId::new(2), [FileId::new(1)]);
    let mut a = ast(2, "a", "func main() { var x = b::recur<i32>(1); }");
    analyze(&mut package, &mut a);
    let instances = &package.file(FileId::new(1)).unwrap().instances.functions;
    assert_eq!(instances.len(), 1);
    let instance = instances.values().next().unwrap();
    let Statement::ReturnBlock(ret) = &instance.body[0] else {
        panic!("return expected")
    };
    let Some(crate::ast::linear::OperandInput {
        source: crate::ast::linear::OperandSource::Call { callee, .. },
        ..
    }) = &ret.value
    else {
        panic!("call expected")
    };
    assert_eq!(
        *callee,
        crate::ast::linear::Callee::Function(instance.symbol)
    );
}

#[test]
fn foreign_recursive_unit_and_symbolic_arguments_keep_template_identity() {
    let mut package = PackageSymbolTable::new();
    let mut b = ast(
        1,
        "b",
        "export unit Node<T> { pub value:T; pub next:$Node<T>; }; export unit Box<T> { pub value:T; };",
    );
    publish(&mut package, &mut b);
    package.set_imports(FileId::new(2), [FileId::new(1)]);
    let mut a = ast(
        2,
        "a",
        "func node(x:$b::Node<i32>) -> $b::Node<i32> { return x; } func<T> same(x:b::Box<T>) -> b::Box<T> { return x; } func main() { var x = same<i32>(b::Box<i32>{1}); }",
    );
    analyze(&mut package, &mut a);
    let node = package
        .file(FileId::new(1))
        .unwrap()
        .types
        .get_by_name(&"b::Node<i32>".into())
        .unwrap();
    let CompileType::Unit(unit) = package.get_type(node) else {
        panic!("unit expected")
    };
    assert_eq!(unit.members.len(), 2);
    let CompileType::Ref(reference) = package.get_type(unit.members[1].member_type) else {
        panic!("reference expected")
    };
    assert_eq!(reference.base, node);
    assert!(node.size(&package) >= 12);
}

#[test]
fn foreign_generic_spans_belong_to_the_definition_file() {
    let source = "// 定义所在文件\n\nexport func<T> id(x:T)->T{return x;}";
    let mut package = PackageSymbolTable::new();
    let mut owner = ast(1, "owner", source);
    publish(&mut package, &mut owner);
    package.set_imports(FileId::new(2), [FileId::new(1)]);
    let mut caller = ast(2, "caller", "func main(){var value=owner::id(1);}");
    analyze(&mut package, &mut caller);
    let file = package.file(FileId::new(1)).unwrap();
    let instance = file.instances.functions.values().next().unwrap();
    assert_eq!(instance.symbol.file_id(), FileId::new(1));
    assert_eq!(
        &source[instance.span.into_range()],
        "export func<T> id(x:T)->T{return x;}"
    );
    assert_eq!(file.functions.get(instance.symbol).span, instance.span);
    let crate::ast::statement::Statement::ReturnBlock(returned) = &instance.body[0] else {
        panic!()
    };
    let Some(crate::ast::linear::OperandInput {
        source: crate::ast::linear::OperandSource::Result { span, .. },
        ..
    }) = &returned.value
    else {
        panic!("return operand expected");
    };
    assert_eq!(&source[span.into_range()], "x");
}

#[test]
fn two_callers_share_the_same_reference_instance() {
    let mut package = PackageSymbolTable::new();
    let mut owner = ast(1, "owner", "export func<T> accept(x:T) {}");
    publish(&mut package, &mut owner);
    for (id, module) in [(2, "first"), (3, "second")] {
        package.set_imports(FileId::new(id), [FileId::new(1)]);
        let mut caller = ast(id, module, "func run() { var x=1; owner::accept(@x); }");
        analyze(&mut package, &mut caller);
    }
    let owner = package.file(FileId::new(1)).unwrap();
    assert_eq!(owner.instances.functions.len(), 1);
    assert_eq!(owner.instances.keys.len(), 1);
}
