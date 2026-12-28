use super::*;

fn check(source: &str, valid: bool) {
    let ast = analyze(source);
    assert!(ast.symbols.instances.functions.is_empty(), "{source}");
    assert_eq!(
        ast.config.error_handle().is_empty(),
        valid,
        "{source}\n{:?}",
        ast.config.error_handle()
    );
}

#[test]
fn return_and_argument_contexts_prove_the_inferred_callee_bound() {
    for (ty, valid) in [("i32", true), ("bool", false)] {
        for probe in [
            format!("func<T> probe()->{ty} {{return make();}}"),
            format!("func<T> probe() {{val x:{ty}=make();}}"),
            format!("func accept(x:{ty}) {{}} func<T> probe() {{accept(make());}}"),
            format!("func<X> accept(x:X) {{}} func<T> probe() {{accept<{ty}>(make());}}"),
            format!("func<T> probe(cb:func({ty})->i32) {{cb(make());}}"),
            format!(
                "unit Box<X> {{pub value:X;}}
                impl Box<X> {{
                    pub func new(x:X)->Box<X> {{return Box<X>{{x}};}}
                }}
                func<T> probe()->Box<{ty}> {{return Box::new(make());}}"
            ),
            format!(
                "unit Sink {{pub n:i32;}} impl Sink {{ pub func accept($self,x:{ty}) {{}} }} func<T> probe(s:Sink) {{s.accept(make());}}"
            ),
            format!(
                "generic Sink(S)=interface S {{func accept($self,x:{ty});}}; func<T:Sink> probe(s:T) {{s.accept(make());}}"
            ),
        ] {
            check(
                &format!("generic Int(T)=T==i32; func<V:Int> make()->V {{return 42;}} {probe}"),
                valid,
            );
        }
    }
}

#[test]
fn forwarded_capability_supplies_the_missing_result_parameter() {
    for (given, valid) in [("bool", true), ("i32", false)] {
        check(
            &format!(
                "generic Reader(I,R)=interface I {{ func read($self)->R; }};
             func<I:Reader<R>,R> get(x:I)->R {{ return x.read(); }}
             func<U:Reader<{given}>> probe(x:U) {{ val result=get(x); if result {{}} }}"
            ),
            valid,
        );
    }
}

#[test]
fn a_known_argument_wins_over_a_wider_result_hint() {
    check(
        "generic Int(T)=T==i32;
           func<I:Int> identity(x:I)->I {return x;}
           func<U> probe()->i64 {return identity(42);}",
        true,
    );
}
