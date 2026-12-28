use super::*;

#[test]
fn a_foreign_constraint_keeps_its_definition_scope_and_authorizes_only_public_methods() {
    for (visibility, accepted) in [("api", true), ("pub", false)] {
        let mut package = PackageSymbolTable::new();
        let mut lib = ast(
            1,
            "lib",
            "generic Inner(T) = interface T {func read($self)->i32;};
             export generic Reader(T) = Inner(T);
             export func<T:Reader> fetch(x:T)->i32 {return x.read();}",
        );
        publish(&mut package, &mut lib);
        package.set_imports(FileId::new(2), [FileId::new(1)]);
        let mut consumer = ast(
            2,
            "consumer",
            &format!(
                "export unit A {{}}
            impl A {{
                {visibility} func read($self)->i32 {{return 12;}}
            }}
            func main()->i32 {{return lib::fetch(A{{}});}}"
            ),
        );
        consumer.analysis(&mut package);
        assert_eq!(
            !consumer.config.is_poisoned(),
            accepted,
            "{:?}",
            consumer.config.error_handle()
        );
    }
}

#[test]
fn exported_capability_is_resolved_through_the_normal_using_table() {
    let mut package = PackageSymbolTable::new();
    let mut lib = ast(1, "lib", "export generic Only(T) = T == i32;");
    publish(&mut package, &mut lib);
    for (file, value, accepted) in [(2, "4", true), (3, "false", false)] {
        package.set_imports(FileId::new(file), [FileId::new(1)]);
        let mut app = ast(
            file,
            &format!("use{file}"),
            &format!(
                "using Limit = lib::Only;
             func<T:Limit> take(x:T){{}} func main(){{take({value});}}"
            ),
        );
        app.analysis(&mut package);
        assert_eq!(
            !app.config.is_poisoned(),
            accepted,
            "{:?}",
            app.config.error_handle()
        );
    }
}

#[test]
fn imported_capability_accepts_public_methods_local_to_the_template() {
    let mut package = PackageSymbolTable::new();
    let mut lib = ast(
        1,
        "lib",
        "generic Inner(T) = interface T {func read($self)->i32;};
        export generic Reader(T) = Inner(T);",
    );
    publish(&mut package, &mut lib);
    package.set_imports(FileId::new(2), [FileId::new(1)]);
    let mut app = ast(
        2,
        "app",
        "unit A {}
        impl A {
            pub func read($self)->i32 {return 12;}
        }
        func<T:lib::Reader> fetch(x:T)->i32 {return x.read();}
        func main()->i32 {return fetch(A{});}",
    );
    app.analysis(&mut package);
    assert!(!app.config.is_poisoned(), "{:?}", app.config.error_handle());
}
