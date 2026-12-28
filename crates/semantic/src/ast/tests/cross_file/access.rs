use super::*;
use crate::ast::ops::*;

#[test]
fn ctfe_entries_are_not_runtime_functions() {
    for (source, expected) in [
        ("func call()->i32{return dep::entry();}", "at runtime"),
        (
            "export const func call()->i32{return dep::entry();}",
            "cannot call other const",
        ),
        (
            "func call(){val ptr=function_get(dep::entry);}",
            "take the address",
        ),
        ("func call()->i32{return dep::id<i32>(1);}", "at runtime"),
        (
            "func call(){val ptr=function_get<i32>(dep::id);}",
            "take the address",
        ),
    ] {
        let mut package = PackageSymbolTable::new();
        let mut dep = ast(
            1,
            "dep",
            "export const func entry()->i32{return 1;} export const func<T> id(x:T)->T{return x;}",
        );
        publish(&mut package, &mut dep);
        analyze(&mut package, &mut dep);
        package.set_imports(FileId::new(2), [FileId::new(1)]);
        let mut user = ast(2, "user", source);
        publish(&mut package, &mut user);
        user.analysis(&mut package);
        let diagnostics = format!("{:?}", user.config.error_handle());
        assert!(diagnostics.contains(expected), "{source}: {diagnostics}");
    }
}

#[test]
fn long_reexport_chains_are_flat_and_do_not_import_the_original_module() {
    let mut package = PackageSymbolTable::new();
    let mut origin = ast(
        1,
        "m1",
        "export unit Item { pub x:i32; }; export using Alias = Item; using Hidden = Item;",
    );
    publish(&mut package, &mut origin);
    for i in 2..=70 {
        let previous = i - 1;
        let id = FileId::new(i);
        package.set_imports(id, [FileId::new(previous)]);
        let mut module = ast_with_imports(
            i,
            &format!("m{i}"),
            &format!(
                "import m{previous}; export using Alias = Local; using Local = m{previous}::Alias;"
            ),
            |name| {
                package
                    .file(FileId::new(previous))
                    .unwrap()
                    .usings
                    .get(name)
                    .cloned()
            },
        );
        publish(&mut package, &mut module);
        let table = &package.file(id).unwrap().usings;
        assert_eq!(table[&format!("m{i}::Alias")], "m1::Item");
        assert_eq!(table[&format!("m{i}::Local")], "m1::Item");
    }
    let scope = ResolveScope::new(FileId::new(71), [FileId::new(70)]);
    assert!(matches!(
        package.lookup_in("m70::Alias", &scope),
        Some(ExportSymbol::Type(_))
    ));
    assert!(package.lookup_in("m70::Local", &scope).is_none());
    assert!(package.lookup_in("m1::Item", &scope).is_none());
}

#[test]
fn imported_types_functions_references_arrays_and_enum_values_build_real_ast() {
    let mut package = PackageSymbolTable::new();
    let mut b = ast(
        1,
        "b",
        "export unit P { pub x:i32; }; export enum E { One, Two }; export func sum(x:i32) -> i32 { return x+1; }",
    );
    publish(&mut package, &mut b);
    analyze(&mut package, &mut b);
    package.set_imports(FileId::new(2), [FileId::new(1)]);
    let mut a = ast(
        2,
        "a",
        "import b; using Alias = b::P; func main() -> i32 { var p:Alias = b::P{1}; var r:$b::P = @p; var ps = [p,p]; var e:b::E = b::E::One; var n = b::sum(r->x); return n; }",
    );
    analyze(&mut package, &mut a);
    let local = package.file(FileId::new(2)).unwrap();
    let ty = package.lookup("b::P", FileId::new(2)).unwrap();
    let ExportSymbol::Type(index) = ty else {
        panic!("type expected")
    };
    assert_eq!(index.file_id(), FileId::new(1));
    assert!(
        local.types.get_by_name(&"b::P".into()).is_none(),
        "no imported declaration copies"
    );
    assert_eq!(index.size(package.arenas()), 4);
}

#[test]
fn loaded_but_unimported_and_private_names_are_not_searchable() {
    for source in [
        "func main() { var p = b::P{1}; }",
        "func main() { var p = b::Private{1}; }",
        "func main() { var x = b::private(); }",
    ] {
        let mut package = PackageSymbolTable::new();
        let mut b = ast(
            1,
            "b",
            "export unit P { pub x:i32; }; unit Private { x:i32; }; func private() -> i32 { return 1; }",
        );
        publish(&mut package, &mut b);
        if !source.contains("b::P{") {
            package.set_imports(FileId::new(2), [FileId::new(1)]);
        }
        let mut a = ast(2, "a", source);
        a.analysis(&mut package);
        assert!(a.config.is_poisoned(), "unexpected acceptance: {source}");
        assert_eq!(a.config.error_handle().errors.len(), 1);
    }
}

#[test]
fn foreign_reference_resolution_preserves_original_base_index() {
    let mut package = PackageSymbolTable::new();
    let mut b = ast(1, "b", "export unit P { pub x:i32; };");
    publish(&mut package, &mut b);
    let mut a = ast(2, "a", "func main() {}");
    analyze(&mut package, &mut a);
    let mut view = ResolveContext::new(
        &mut package,
        ResolveScope::new(FileId::new(2), [FileId::new(1)]),
    );
    let span = (0..1).into();
    let ty = TempType::Reference {
        inner: Box::new((
            TempType::Path(TempPath {
                segments: vec!["b".into(), "P".into()],
            }),
            span,
        )),
        mutable: false,
    };
    let index = resolve_type(&mut a.config, (ty, span), &mut view, None).unwrap();
    let CompileType::Ref(reference) = view.get_type(index) else {
        panic!("reference expected")
    };
    assert_eq!(index.file_id(), FileId::TYPES);
    assert_eq!(reference.base.file_id(), FileId::new(1));
    assert_eq!(index.format(&view), "$b::P");
}

#[test]
fn imported_public_interfaces_work_but_private_members_stay_inaccessible() {
    for (source, accepted) in [
        (
            "func main() -> i32 { var p = b::P::new(1); return p.get(); }",
            true,
        ),
        (
            "func main() -> i32 { var p = b::P::new(1); return p.x; }",
            false,
        ),
        (
            "func main() -> i32 { var p = b::P::new(1); return p.private(); }",
            false,
        ),
    ] {
        let mut package = PackageSymbolTable::new();
        let mut b = ast(
            1,
            "b",
            "export unit P { x:i32; }; impl P { export func new(x:i32)->P { return P{x}; } api func get($self) -> i32 { return self->x; } func private($self) -> i32 { return self->x; } }",
        );
        publish(&mut package, &mut b);
        analyze(&mut package, &mut b);
        package.set_imports(FileId::new(2), [FileId::new(1)]);
        let mut a = ast(2, "a", source);
        a.analysis(&mut package);
        assert_eq!(
            !a.config.is_poisoned(),
            accepted,
            "{source}: {:?}",
            a.config.error_handle()
        );
    }
}
