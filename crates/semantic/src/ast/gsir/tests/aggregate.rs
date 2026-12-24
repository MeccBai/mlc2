use super::*;

#[test]
fn unused_aggregates_preserve_nested_element_types() {
    for body in [
        "val items=[x]; items[0].missing();",
        "val b=Box{x}; b.item.missing();",
        "val b=Box<T>{x}; b.item.missing();",
        "val b:Box<T> = {x}; b.item.missing();",
        "val b=Box{[x]}; b.item[0].missing();",
    ] {
        let source = format!("unit Box<T> {{pub item:T;}} func<T> probe(x:T){{{body}}}");
        let ast = analyze(&source);
        let errors = &ast.config.error_handle().errors;
        assert_eq!(errors.len(), 1, "{source}: {errors:?}");
        assert!(
            format!("{errors:?}").contains("requires method `missing`"),
            "{source}: {errors:?}"
        );
    }
}

#[test]
fn unused_aggregates_check_known_field_and_element_expectations() {
    for body in [
        "val a=[true,1];",
        "val a:[bool:1]=[1];",
        "val a:[bool:1]=[true,false];",
        "val b=Box<bool>{1};",
        "val b:Box<bool> = Box{1};",
        "val b:Box<bool> = {1};",
        "val b=Box<T>{x,x};",
        "val b=Outer<T>{Box{false}};",
    ] {
        let source = format!(
            "unit Box<T>{{pub item:T;}} unit Outer<T>{{pub inner:Box<T>;}} func<T> probe(x:T){{{body}}}"
        );
        let ast = analyze(&source);
        let errors = &ast.config.error_handle().errors;
        assert_eq!(errors.len(), 1, "{source}: {errors:?}");
    }
}

#[test]
fn nested_generic_aggregate_visits_each_consumed_value_once() {
    let ast = analyze(
        "unit Box<T>{pub item:T;} unit Outer<T>{pub inner:Box<T>;}
        func<T> probe(x:T)->[Outer<T>:1] {return [Outer{Box{x}}];}",
    );
    assert!(!ast.config.is_poisoned(), "{:?}", ast.config.error_handle());
}

#[test]
fn unused_unit_construction_proves_forwarded_bounds() {
    for (parameter, valid) in [("T", false), ("T:Readable", true)] {
        for expr in ["Box<T>{x}", "Box{x}"] {
            let source = format!(
                "generic Readable(T)=interface T {{func read($self)->i32;}};
                unit Box<U:Readable>{{pub item:U;}}
                func<{parameter}> probe(x:T){{val b={expr};}}"
            );
            let ast = analyze(&source);
            let errors = &ast.config.error_handle().errors;
            assert_eq!(errors.is_empty(), valid, "{source}: {errors:?}");
            if !valid {
                assert!(
                    format!("{errors:?}").contains("Readable"),
                    "{source}: {errors:?}"
                );
            }
        }
    }
}

#[test]
fn integer_field_cannot_initialize_an_unconstrained_parameter() {
    for (parameter, valid) in [("T", false), ("T:Int", true)] {
        let source = format!(
            "generic Int(V)=V==i32;
            unit Box<U>{{pub item:U;}}
            func<{parameter}> probe()->Box<T>{{return Box<T>{{42}};}}"
        );
        let ast = analyze(&source);
        let errors = &ast.config.error_handle().errors;
        assert_eq!(errors.is_empty(), valid, "{source}: {errors:?}");
    }
}

#[test]
fn unused_union_constructors_require_one_exact_candidate() {
    for (values, valid) in [
        ("true", true),
        ("x", false),
        ("", false),
        ("1,2", false),
        ("1", false),
    ] {
        let source = format!(
            "union Choice = i64 | bool; func<T> probe(x:T) -> Choice {{return Choice{{{values}}};}}"
        );
        let ast = analyze(&source);
        let errors = &ast.config.error_handle().errors;
        assert_eq!(errors.len(), usize::from(!valid), "{source}: {errors:?}");
    }
}

#[test]
fn spread_operands_preserve_known_aggregate_fields() {
    for (body, valid) in [
        ("val x = Row{1,ROW,true};", true),
        ("val x = Row{true,ROW,true};", false),
        ("val x = Row{1,ROW,1};", false),
        ("val x = Row{1,ROW,2,3,true};", false),
        ("val x = Row{1,ROW,ROW,true};", true),
        ("val x = Tuple<i32,i32,bool>{1,ROW,true};", true),
        ("val x = Tuple<i32,i32,bool>{1,ROW,1};", false),
        ("val x = Tuple<i32,P,bool>{1,ROW,true};", true),
        ("val x = Tuple<i32,P,bool>{1,ROW,1};", false),
        ("val x:[i32:3] = [ROW,1];", true),
        ("val x:[i32:3] = [ROW,true];", false),
        ("val x:[i32:1] = [1,ROW,2];", false),
        ("val x = [1,ROW,true];", false),
        ("val x = Choice{ROW,true};", true),
        ("val x = Choice{ROW,1};", false),
        ("val x = Choice{true,ROW,true};", false),
    ] {
        let source = format!(
            "import std::meta; using _ = std::meta::Tuple;
            unit Row {{pub a:i32;pub b:i32;pub c:bool;}}
            union Choice=bool|str;
            func<T,P:std::meta::Types> probe(){{ {body} }}"
        )
        .replace(
            "ROW",
            "static for field in std::meta::members_of<T>() { 1 }",
        );
        let ast = analyze(&source);
        let errors = ast.config.error_handle();
        assert_eq!(errors.is_empty(), valid, "{source}: {errors:?}");
    }
}
