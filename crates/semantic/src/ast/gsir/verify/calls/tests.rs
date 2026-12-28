use super::*;
use crate::ast::{AnalyzedAst, config::FileId};
use crate::diagnostic::{error::ErrorHandle, warning::WarningHandle};

fn analyze(source: &str) -> AnalyzedAst {
    let tokens = crate::lexer::tokenize(source).unwrap();
    let (module, errors) = crate::parser::parse(&tokens.tokens, source.len());
    assert!(errors.is_empty(), "{errors:?}\n{source}");
    let ast = AnalyzedAst::new(
        crate::ast::config::GlobalConfig::for_file(
            FileId::new(1),
            vec![],
            String::new(),
            "calls".into(),
            ErrorHandle::new("calls".into()),
            WarningHandle::new("calls".into()),
        ),
        module.unwrap(),
    );
    assert!(ast.symbols.instances.functions.is_empty());
    ast
}

#[test]
fn spreads_resolve_fixed_names_but_defer_member_selection() {
    for (expr, error) in [
        (
            "absent(x.std::meta::replace(field.name))",
            Some(ResolveError::UnknownFunction),
        ),
        (
            "identity(absent(x.std::meta::replace(field.name)))",
            Some(ResolveError::UnknownFunction),
        ),
        (
            "identity(missing.std::meta::replace(field.name))",
            Some(ResolveError::UnknownVariable),
        ),
        ("identity(x.std::meta::replace(field.name))", None),
        ("x.std::meta::replace(field.name).dependent()", None),
    ] {
        let source = format!(
            "import std::meta;
             func<U> identity(value:U)->U {{return value;}}
             func<I:std::meta::Types> transform(x:std::meta::Tuple<I>) {{
                 val row = std::meta::Tuple<I>{{
                     static for field in std::meta::members_of<std::meta::Tuple<I>>() {{ {expr} }}
                 }};
             }}"
        );
        let ast = analyze(&source);
        assert_eq!(
            ast.config.error_handle().first_error(),
            error.map(CompileError::Resolve),
            "{source:?}"
        );
        assert!(
            ast.config.error_handle().errors.len() <= 1,
            "{:?}",
            ast.config.error_handle()
        );
    }
}

#[test]
fn spread_width_and_move_count_depend_on_specialization() {
    let source = "import std::meta;
        func sink(a:i32,b:i32) {}
        func<U> consume(x:U)->i32 {return 0;}
        func<T,U> probe(x:U,field:i32)->U {
            sink(static for field in std::meta::members_of<T>() { consume(x) });
            sink(field,field);
            return x;
        }";
    let ast = analyze(source);
    assert!(
        ast.config.error_handle().is_empty(),
        "{:?}",
        ast.config.error_handle()
    );
}

#[test]
fn symbolic_call_results_keep_nested_owners_and_parameter_identity() {
    for (binding, operation, valid) in [
        ("Box<T>::new(x)", "read", true),
        ("Box<T>::new(x)", "not_present", false),
        ("wrap(x)", "read", true),
        ("wrap(x)", "not_present", false),
        ("outer.inner()", "read", true),
        ("outer.inner()", "not_present", false),
    ] {
        let source = format!(
            "export unit<A> Box {{pub value:A;}}
             impl Box<A> {{
                 func new(value:A)->Box<A>{{return Box<A>{{value}};}}
                 api func read($self)->$A{{return @self->value;}}
             }}
             export unit<V> Outer {{pub value:Box<V>;}}
             impl Outer<V> {{
                 api func inner($self)->Box<V>{{return self->value;}}
             }}
             func<U> wrap(x:U)->Box<U>{{return Box<U>{{x}};}}
             func<T> probe(x:T,outer:Outer<T>){{val b={binding};b.{operation}();}}"
        );
        let ast = analyze(&source);
        assert_eq!(
            ast.config.error_handle().first_error(),
            (!valid).then_some(CompileError::Resolve(ResolveError::UnknownInterface)),
            "{:?}\n{source}",
            ast.config.error_handle()
        );
    }
}

#[test]
fn nested_results_forward_the_callers_capabilities() {
    for (bound, valid) in [(":Read", true), ("", false)] {
        let source = format!(
            "generic Read(T)=interface T {{func read($self)->i32;}};
             unit<A> Box {{pub value:A;}}
             func<U> wrap(x:U)->Box<U>{{return Box<U>{{x}};}}
             func<T{bound}> probe(x:T){{val b=wrap(x);b.value.read();}}"
        );
        let ast = analyze(&source);
        assert_eq!(
            ast.config.error_handle().is_empty(),
            valid,
            "{:?}\n{source}",
            ast.config.error_handle()
        );
    }
}

#[test]
fn unused_templates_resolve_names_and_check_arity() {
    for (source, expected) in [
        (
            "func<T> test(x:T) {missing_function(1);}",
            CompileError::Resolve(ResolveError::UnknownFunction),
        ),
        (
            "func<T> test(x:T) {val local = missing_value;}",
            CompileError::Resolve(ResolveError::UnknownVariable),
        ),
        (
            "func<T> test(x:T) {later();} func later(x:i32) {}",
            CompileError::IllegalUse(IllegalUseError::ArgumentCountMismatch),
        ),
    ] {
        let ast = analyze(source);
        assert_eq!(
            ast.config.error_handle().first_error(),
            Some(expected),
            "{source}"
        );
    }
}

#[test]
fn calls_require_guarantees_and_preserve_parameter_identity() {
    for (bound, valid) in [
        ("", false),
        (":Read", true),
        (":Equivalent", true),
        (":Sometimes", false),
    ] {
        for call in ["needs(x)", "needs<U>(x)", "needs(identity(x))"] {
            let source=format!("generic Read(T)=interface T {{func read($self)->i32;}};
                    generic Equivalent(V)=interface V {{func read($self)->i32;func write($mut self);}};
                    generic Sometimes(S)=Read(S)||interface S {{func other($self);}};
                    func<U{bound}> forward(x:U) {{{call};}}
                    func<V> identity(x:V)->V {{return x;}}
                    func<T:Read> needs(x:T) {{}}");
            let ast = analyze(&source);
            assert_eq!(
                ast.config.error_handle().is_empty(),
                valid,
                "{:?}\n{source}",
                ast.config.error_handle()
            );
        }
    }
}

#[test]
fn fully_known_bound_is_checked_even_without_an_instance() {
    let ast = analyze(
        "generic Read(T)=interface T {func read($self)->i32;};
            func<T:Read> needs(x:T) {}
            func<U> forward(x:U) {needs(1);}",
    );
    assert!(!ast.config.error_handle().is_empty());
}

#[test]
fn send_proof_follows_references_into_cross_thread_calls() {
    for (bound, valid) in [("", false), (":Send", true)] {
        let source = format!(
            "import std::meta;
                generic Send(T)=std::meta::send_able(T);
                #[async]# unit Job {{pub id:i32;}};
                func<V> submit(payload:V)->Job {{return Job{{1}};}}
                func<U{bound}> start(x:$U) {{val job=submit(x);}}"
        );
        let ast = analyze(&source);
        assert_eq!(
            ast.config.error_handle().is_empty(),
            valid,
            "{:?}\n{source}",
            ast.config.error_handle()
        );
    }
}

#[test]
fn forwarding_a_parameterized_requirement_checks_its_arguments() {
    for (ty, valid) in [("i32", true), ("bool", false)] {
        let source = format!(
            "generic Read(T,R)=interface T {{func read($self)->R;}};
               func<U:Read<{ty}>> forward(x:U) {{needs(x);}}
               func<T:Read<i32>> needs(x:T) {{}}"
        );
        let ast = analyze(&source);
        assert_eq!(
            ast.config.error_handle().is_empty(),
            valid,
            "{:?}\n{source}",
            ast.config.error_handle()
        );
    }
}

#[test]
fn call_degradation_compares_normalized_signatures() {
    for (inputs, result, valid) in [
        ("bool", "i32", true),
        ("i32", "i32", false),
        ("bool", "bool", false),
    ] {
        let source=format!("generic Shared(F, In, Out)=interface F {{#[operator(Call)]# func invoke($self,x:In)->Out;}};
            generic Exclusive(F, Out, In)=interface F {{#[operator(CallMut)]# func invoke($mut self,x:In)->Out;}};
            func<T:Exclusive<i32,bool>> needs(x:T) {{}}
            func<T:Shared<{inputs},{result}>> pass(x:T) {{needs(x);}}");
        let ast = analyze(&source);
        assert_eq!(
            ast.config.error_handle().is_empty(),
            valid,
            "{:?}\n{source}",
            ast.config.error_handle()
        );
    }
}

#[test]
fn a_function_field_forwards_a_symbolic_type_pack() {
    let ast = analyze(
        "import std::meta;
        using _ = std::meta::Tuple;
        unit<R,T:std::meta::Types> Bind {
            pub callback:func(T)->R;
            pub args:Tuple<T>;
        }
        func<R,T:std::meta::Types> use_parts(f:func(T)->R,args:Tuple<T>) {}
        func<T:std::meta::Types> forward(b:Bind<i32,T>) {
            use_parts<i32,T>(b.callback,b.args);
        }",
    );
    assert!(
        ast.config.error_handle().is_empty(),
        "{:?}",
        ast.config.error_handle()
    );
}

#[test]
fn spread_arguments_are_checked_from_both_ends() {
    for (body, valid) in [
        ("sink(1,ROW,true);", true),
        ("sink(true,ROW,true);", false),
        ("sink(1,ROW,1);", false),
        ("sink(1,ROW,true,ROW,true);", false),
        ("sink(1,ROW,2,ROW,true);", true),
        ("sink(ROW,true,ROW);", true),
        ("std::bit::and(ROW,1);", true),
        ("std::bit::and(ROW,\"value\");", false),
        ("std::bit::and(1,2,ROW,3);", false),
        ("sink(1,2,ROW,3,true);", false),
        ("caller.call(1,ROW,true);", true),
        ("caller.call(1,ROW,2);", false),
        ("fp(1,ROW,true);", true),
        ("fp(1,ROW,2);", false),
        // The last argument may be either the ordinary value or the
        // environment. Two fixed values require an explicit environment.
        ("with_env(ROW,1);", true),
        ("with_env(ROW,true);", true),
        ("with_env(1,ROW,2);", false),
        ("with_env(1,ROW,true);", true),
        ("with_env(true,ROW);", false),
    ] {
        let source = format!(
            "import std::meta; import std::bit;
            generic Caller(C) = interface C {{ func call($self,a:i32,b:i32,c:bool); }};
            func sink(a:i32,b:i32,c:bool) {{}}
            func with_env(a:i32,env flag:bool) {{}}
            func<T,C:Caller> probe(caller:C,fp:func(i32,i32,bool)) {{ {body} }}"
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

#[test]
fn symbolic_signatures_reject_fixed_conflicts_during_forwarding() {
    for (head, ret, valid) in [
        ("bool", "i32", true),
        ("i32", "i32", false),
        ("bool", "bool", false),
    ] {
        let src = format!(
            "import std::meta;
            generic Shared(F, P:std::meta::Types)=interface F {{
                #[operator(Call)]# func invoke($self,head:{head},args:P)->{ret};
            }};
            generic Exclusive(F,P:std::meta::Types)=interface F {{
                #[operator(CallMut)]# func invoke($mut self,head:bool,args:P)->i32;
            }};
            func<T:Exclusive<P>,P:std::meta::Types> needs(x:T){{}}
            func<T:Shared<P>,P:std::meta::Types> pass(x:T){{needs<T,P>(x);}}"
        );
        let ast = analyze(&src);
        let errors = ast.config.error_handle();
        assert_eq!(errors.is_empty(), valid, "{src}: {errors:?}");
        if !valid {
            assert!(format!("{errors:?}").contains("must satisfy"), "{errors:?}");
        }
    }
}
