//! Keep the enclosing template unused. Its known outer shapes already rule
//! out these assignments, even when their nested arguments are symbolic.
use super::*;
use crate::diagnostic::error::{CompileError, IllegalUseError};

fn check(source: &str, valid: bool) {
    let ast = analyze(source);
    assert!(ast.symbols.instances.functions.is_empty(), "{source}");
    assert!(ast.symbols.instances.interfaces.is_empty(), "{source}");
    let errors = ast.config.error_handle();
    assert_eq!(
        errors.errors.len(),
        usize::from(!valid),
        "{source}\n{errors:?}"
    );
    if !valid {
        let mismatch = match errors.first_error() {
            Some(CompileError::IllegalUse(IllegalUseError::Capability { reason })) => {
                assert!(
                    !reason.contains('\0') && !reason.contains("ArenaIndex"),
                    "{reason}"
                );
                reason.contains("Expected")
            }
            Some(CompileError::IllegalUse(IllegalUseError::TypeMismatched { .. })) => true,
            _ => false,
        };
        assert!(mismatch, "{source}\n{errors:?}");
    }
}

#[test]
fn equal_layouts_do_not_make_named_units_assignable() {
    for (name, valid) in [("Left", true), ("Right", false)] {
        check(
            &format!(
                "unit Left {{pub x:i32;}} unit Right {{pub x:i32;}}
                 func<T> probe(x:{name}) {{val y:Left = x;}}"
            ),
            valid,
        );
    }
}

#[test]
fn unused_standard_library_shapes_check_fields_and_returns() {
    for (source, valid, invalid) in [
        (
            "unit Pair<K,V> {pub key:K; pub value:V;}
             unit Map<K,V> {entries:res $mut Pair<K,V>; length:u64;}
             impl Map<K,V> { pub func len($self)->u64 {return VALUE;} }",
            "self->length",
            "self->entries",
        ),
        (
            "unit Deque<T> {pub item:T;}
             unit Heap<T> {pub items:Deque<T>;}
             func<T> probe(items:Deque<T>)->Heap<T> {return Heap{VALUE};}",
            "items",
            "false",
        ),
        (
            "unit Map<K,V> {pub key:K; pub value:V;}
             unit Set<T> {pub items:Map<T,bool>;}
             func<T> probe(items:Map<T,bool>)->Set<T> {return VALUE;}",
            "Set{items}",
            "items",
        ),
        (
            "unit Text {pub len:u64;}
             func<T> probe(output:Text)->Text {return VALUE;}",
            "output",
            "true",
        ),
    ] {
        check(&source.replace("VALUE", valid), true);
        check(&source.replace("VALUE", invalid), false);
    }
}

#[test]
fn implicit_union_injection_is_exact_and_one_level() {
    let declarations = "unit Item {pub value:i32;}
        union Choice = Item | i64;
        union Outer = Choice | bool;";
    for (source, target, valid) in [
        ("Item", "Choice", true),
        ("Choice", "Outer", true),
        ("bool", "Outer", true),
        ("i32", "Choice", false),
        ("Item", "Outer", false),
    ] {
        check(
            &format!("{declarations} func<T> probe(x:{source})->{target} {{return x;}}"),
            valid,
        );
    }
}

#[test]
fn structural_checks_preserve_reference_weakening_and_resource_bindings() {
    check("func<T> probe(x:$mut T)->$T {return x;}", true);
    check("func<T> probe(x:$T)->$mut T {return x;}", false);
    check(
        "resource Handle:i32 {null=-1; deconstruct=release(self);}
         func release(n:i32) {}
         func<T> probe(n:i32) {var h:res<Handle> = n;}",
        true,
    );
    check("func<T> probe() {val bytes:[i8:4] = \"ab\";}", true);
    check("func<T> probe() {val bytes:[i8:1] = \"é\";}", false);
    check("func<T> probe() {val bytes:[i8:2] = \"é\";}", true);
    check("func<T> probe(s:str) {val bytes:[i8:4] = s;}", false);
    check(
        "unit Item {pub x:i32;} func<T> probe()->Item {return todo();}",
        true,
    );
}

#[test]
fn diagnostics_render_projections_inside_symbolic_types() {
    for (source, expected) in [
        (
            "generic HasItem(T)=interface T {using Item;};
             func<T:HasItem> probe(x:$mut [T::Item:2])->bool {return x;}",
            "$mut [T::Item,2]",
        ),
        (
            "generic Invoke(F)=interface F {
                 #[operator(Call)]# func invoke($self)->i32;
             };
             func<F:Invoke> probe(x:std::meta::Tuple<std::meta::return_of<F>,F>)->bool {return x;}",
            "std::meta::Tuple<std::meta::return_of<F>,F>",
        ),
        (
            "generic Invoke(F)=interface F {
                 #[operator(Call)]# func invoke($self,x:i32)->i32;
             };
             func<F:Invoke> probe(x:std::meta::Tuple<std::meta::args_of<F>>)->bool {return x;}",
            "std::meta::Tuple<std::meta::args_of<F>>",
        ),
        (
            "generic Source(T)=interface T {using Item;};
             func<T:Source> probe(x:func(T)->T::Item)->bool {return x;}",
            "func(T)->T::Item",
        ),
        (
            "generic Source(I)=interface I {using Item;};
             generic Sources(P:std::meta::Types)=all(P,Source);
             func<I:Sources> probe(x:std::meta::Tuple<I::Item>)->bool {return x;}",
            "std::meta::Tuple<I::Item>",
        ),
        (
            "generic Source(T)=interface<R> T {func read($self)->R;};
             func<T:Source> probe(x:T) {x.read().missing();}",
            "Type parameter `R`",
        ),
    ] {
        let ast = analyze(&format!("import std::meta; {source}"));
        let diagnostics = ast.config.error_handle();
        let Some(CompileError::IllegalUse(IllegalUseError::Capability { reason })) =
            diagnostics.first_error()
        else {
            panic!("{source}: {diagnostics:?}");
        };
        assert!(reason.contains(expected), "{source}: {reason}");
        assert!(
            !reason.contains('\0') && !reason.contains("ArenaIndex"),
            "{reason}"
        );
    }
}
