use super::*;

#[test]
fn external_instance_calls_require_export_and_public_independently() {
    for (visibility, self_allowed, object_allowed) in [
        ("", false, false),
        ("pub", false, false),
        ("export", true, false),
        ("api", true, true),
    ] {
        let mut package = PackageSymbolTable::new();
        let mut owner = ast(
            1,
            "b",
            &format!("export unit One {{}}; impl One {{ {visibility} func f($self) {{}} }}"),
        );
        publish(&mut package, &mut owner);
        for (id, source, allowed) in [
            (2, "impl b::One { func m($self) { self->f(); } }", self_allowed),
            (3, "func m(x:$b::One) { x->f(); }", object_allowed),
            (4, "func m(x:$b::One) { b::One::f(x); }", object_allowed),
        ] {
            package.set_imports(FileId::new(id), [FileId::new(1)]);
            let mut caller = ast(id, &format!("caller{id}"), source);
            caller.analysis(&mut package);
            assert_eq!(
                !caller.config.is_poisoned(),
                allowed,
                "{visibility}: {source}: {:?}",
                caller.config.error_handle()
            );
        }
    }
}

#[test]
fn exported_declarations_reject_private_types_before_body_analysis() {
    for declaration in [
        "export func make() -> One {}",
        "impl One { export func new() {} }",
        "export func take(x:[$One:2]) {}",
        "export func take(callback:func() -> One) {}",
        "export unit Box<T> { value:T; }; export func take(x:Box<One>) {}",
        "export unit Wrapper { value:One; };",
    ] {
        let mut package = PackageSymbolTable::new();
        let mut owner = ast(1, "b", &format!("unit One {{}}; {declaration}"));
        owner.export(&mut package);
        assert_eq!(
            owner.config.error_handle().first_error(),
            Some(CompileError::IllegalUse(
                IllegalUseError::PrivateTypeInExport {
                    name: "b::One".into()
                }
            )),
            "{declaration}"
        );
    }
}

#[test]
fn interface_visibility_keeps_public_and_export_independent() {
    for (visibility, public, exported) in [
        ("", false, false),
        ("pub", true, false),
        ("export", false, true),
        ("api", true, true),
    ] {
        for generic in [false, true] {
            let mut package = PackageSymbolTable::new();
            let signature = if generic {
                "<T> get(x:T) -> T { return x; }"
            } else {
                " get() -> i32 { return 1; }"
            };
            let mut owner = ast(
                1,
                "owner",
                &format!("export unit P {{}}; impl P {{ {visibility} func{signature} }}"),
            );
            let exports = owner.export(&mut package);
            assert!(
                !owner.config.is_poisoned(),
                "{:?}",
                owner.config.error_handle()
            );
            let name = "owner::P::get";
            let symbol = if exported {
                exports.searchable[name]
            } else {
                exports.inner[name]
            };
            assert_eq!(exports.searchable.contains_key(name), exported);
            assert_eq!(exports.inner.contains_key(name), !exported);
            let ExportSymbol::Interface {
                index,
                generic: actual_generic,
            } = symbol
            else {
                panic!("expected an interface")
            };
            assert_eq!(actual_generic, generic);
            let symbol = package.get_interface(index, generic);
            assert_eq!((symbol.public, symbol.exported), (public, exported));

            package.set_imports(FileId::new(2), [FileId::new(1)]);
            let call = if generic {
                "owner::P::get<i32>(1)"
            } else {
                "owner::P::get()"
            };
            let mut caller = ast(2, "caller", &format!("func main() {{ var x = {call}; }}"));
            caller.analysis(&mut package);
            assert_eq!(
                !caller.config.is_poisoned(),
                exported,
                "visibility={visibility}, generic={generic}: {:?}",
                caller.config.error_handle()
            );
        }
    }
}

#[test]
fn importing_an_exported_type_does_not_make_it_a_generic_constraint() {
    let mut package = PackageSymbolTable::new();
    let mut owner = ast(1, "owner", "export unit Reader {};");
    publish(&mut package, &mut owner);
    package.set_imports(FileId::new(2), [FileId::new(1)]);
    let mut caller = ast(2, "caller", "func<T:owner::Reader> verify(value:T) {}");
    caller.export(&mut package);
    assert_eq!(
        caller.config.error_handle().first_error(),
        Some(CompileError::Resolve(
            crate::diagnostic::error::ResolveError::UnknownConstraint
        ))
    );
}
