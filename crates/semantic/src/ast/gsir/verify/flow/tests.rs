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
