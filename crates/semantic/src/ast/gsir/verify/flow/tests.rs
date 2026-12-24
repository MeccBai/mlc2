use crate::ast::{AnalyzedAst, config::FileId};
use crate::diagnostic::{error::ErrorHandle, warning::WarningHandle};

/// None of the templates here is instantiated.
fn check(src: &str, expected: Option<&str>) {
    let tokens = crate::lexer::tokenize(src).unwrap();
    let (module, errors) = crate::parser::parse(&tokens.tokens, src.len());
    assert!(errors.is_empty(), "{src}\n{errors:?}");
    let config = crate::ast::config::GlobalConfig::for_file(
        FileId::new(1),
        vec![],
        String::new(),
        "flow.mml".into(),
        ErrorHandle::new("flow.mml".into()),
        WarningHandle::new("flow.mml".into()),
    );
    let ast = AnalyzedAst::new(config, module.unwrap());
    let errors = ast.config.error_handle();
    match expected {
        Some(msg) => assert!(format!("{errors:?}").contains(msg), "{src}\n{errors:?}"),
        None => assert!(errors.is_empty(), "{src}\n{errors:?}"),
    }
}

#[test]
fn bare_return_requires_a_value_in_unused_nonvoid_templates() {
    for source in [
        "func<T> probe(x:T)->T {return;}",
        "unit Writer {} Writer::func<K> kind(x:K)->u8 {return;}",
        "export union Maybe<T> = T | bool; api Maybe<T>::func unwrap('self)->'T {return;}",
        "func<const N:u64> probe()->u64 {if true {return;} return N;}",
    ] {
        check(source, Some("ReturnValueRequired"));
    }
}

#[test]
fn bare_return_preserves_void_and_dependent_callable_returns() {
    check("func<T> probe(x:T) {return;}", None);
    check("func done() {} func<T> probe(x:T) {return done();}", None);
    check(
        "import std::meta;
         generic Invoke(F,R) = interface F {#[operator(Call)]# func invoke($self)->R;};
         func<F:Invoke<std::meta::return_of<F>>> probe(f:F)->std::meta::return_of<F> {return;}",
        None,
    );
}

#[test]
fn moves_only_meet_at_reachable_joins() {
    check(
        "func<T> choose(x:T,b:bool)->T {if b {return x;}return x;}",
        None,
    );
    check(
        "func<T> choose(x:T,b:bool)->T {if b {val a=x;}return x;}",
        Some("Copy"),
    );
    check(
        "func<T> choose(x:T,b:bool)->T {return if b {x} else {x};}",
        None,
    );
}

#[test]
fn loops_join_continue_but_not_break_or_return() {
    for (exit, expected) in [
        ("break;", None),
        ("return;", None),
        ("continue;", Some("Copy")),
        ("", Some("Copy")),
    ] {
        check(
            &format!("func<T> run(x:T,b:bool){{while b {{val a=x;{exit}}}}}"),
            expected,
        );
    }
    check(
        "func<T> run(x:T,b:bool)->T {while b {val a=x;break;}return x;}",
        Some("Copy"),
    );
}

#[test]
fn overwrite_initializes_a_fresh_value_on_every_back_edge() {
    check(
        "func<T> run(var x:T,b:bool)->T {while b {val a=x;x=a;}return x;}",
        None,
    );
    check(
        "func<T> run(var x:T,b:bool)->T {while b {val a=x;if b {x=a;}}return x;}",
        Some("Copy"),
    );
}

#[test]
fn sibling_fields_are_independent_but_a_whole_read_overlaps_them() {
    let pair = "unit Pair<T> {pub a:T;pub b:T;};";
    for (last, expected) in [("p.b", None), ("p.a", Some("Copy")), ("p", Some("Copy"))] {
        check(
            &format!("{pair}func<T> split(p:Pair<T>){{val first=p.a;val second={last};}}"),
            expected,
        );
    }
}

#[test]
fn for_requires_the_accessor_for_its_binding_mode() {
    let decl = "generic Cursor(I,T) = interface I {
        func has_next($self)->bool;
        func to_next($mut self);
        func get_value($mut self)->T;
    };";
    check(
        &format!("{decl}func<I:Cursor<T>,T> walk(it:I){{for x in it {{val a=x;}}}}"),
        None,
    );
    check(
        &format!("{decl}func<I:Cursor<T>,T> walk(it:I){{for $x in it {{}}}}"),
        Some("get_ref"),
    );
}

#[test]
fn known_generic_union_checks_match_exhaustiveness() {
    check(
        "union Either<T,U> = T|U; func<T,U> read(v:Either<T,U>){match x = v {T=>{}}}",
        Some("exhaustive"),
    );
}

#[test]
fn propagation_preserves_the_declared_success_payload_in_unused_templates() {
    let declarations = "unit End {}; union Step<E, V> = V ? E;
        generic Stream(S, A) = interface S { func next($mut self) -> Step<End,A>; };
        generic Inspect(X) = interface X { func inspect($self); };";
    for source in ["source.next()?", "input?"] {
        for (method, expected) in [
            ("inspect", None),
            ("not_present", Some("requires method `not_present`")),
        ] {
            check(
                &format!(
                    "{declarations}
                    func<S:Stream<T>,T:Inspect> probe(var source:S, input:Step<End,T>) -> Step<End,T> {{
                        val item = {source};
                        item.{method}();
                        return item;
                    }}"
                ),
                expected,
            );
        }
    }
}

#[test]
fn propagation_reuses_the_success_type_for_move_checking() {
    check(
        "unit End {}; union Step<V> = V ? End;
        func<T> probe(input:Step<T>) -> Step<T> {
            val item = input?;
            val moved = item;
            return item;
        }",
        Some("Copy"),
    );
}

#[test]
fn propagation_substitutes_nested_success_types() {
    check(
        "unit End {}; unit Box<V> { pub value:V; }; union Step<V> = Box<V> ? End;
        func<T> probe(input:Step<T>) -> Step<T> {
            val item = input?;
            item.value.not_present();
            return item;
        }",
        Some("requires method `not_present`"),
    );
}

#[test]
fn propagation_checks_the_failure_type_before_instantiation() {
    let decl = "unit End{}; union Step<V,E> = V ? E;";
    for (out, expected) in [
        ("Step<bool,End>", None),
        ("Step<bool,i32>", Some("must exactly match")),
        ("bool", Some("requires a propagation union")),
    ] {
        check(
            &format!("{decl} func<T> probe(input:Step<T,End>)->{out}{{val v=input?;return true;}}"),
            expected,
        );
    }
    check(
        "func<T> probe(input:i32)->i32{ return input?; }",
        Some("requires a union or enum"),
    );
}

#[test]
fn nested_value_scopes_restore_the_enclosing_type() {
    check(
        "func<T> probe(b:bool,x:T)->T {return if b { val y=if b {1} else {2}; x } else {x};}",
        None,
    );
    check(
        "func<T> probe(b:bool,x:T)->T {return if b { val y=if b {1} else {2}; x } else {false};}",
        Some("Expected"),
    );
}
#[test]
fn unused_signatures_preserve_nested_type_identity() {
    for (ty, other) in [
        ("[T:2]", "[U:2]"),
        ("[T:2]", "[T:3]"),
        ("Box<T>", "Box<U>"),
        ("Box<[T:2]>", "Box<[U:2]>"),
    ] {
        check(
            &format!(
                "unit Box<V>{{pub value:V;}} func<T,U> probe(input:{ty})->{other}{{return input;}}"
            ),
            Some("Expected"),
        );
    }
    check(
        "unit Box<V>{pub value:V;} func<T> probe(input:Box<[T:2]>)->Box<[T:2]>{return input;}",
        None,
    );
}
#[test]
fn function_addresses_preserve_parameter_and_return_types() {
    for (arg, expected) in [("1", None), ("true", Some("Expected"))] {
        check(
            &format!(
                "func even(i:i32)->bool{{return true;}} func<T> probe(){{val f=function_get(even);if f({arg}) {{}}}}"
            ),
            expected,
        );
    }
    check(
        "func id(i:i32)->i32{return i;} func<T> probe(){val f=function_get(id);if f(1){}}",
        Some("Expected"),
    );
}
