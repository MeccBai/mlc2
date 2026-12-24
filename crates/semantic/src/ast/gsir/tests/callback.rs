use super::*;

const INVOKE: &str = "
    import std::meta;
    generic Invoke(F,R)=interface F {
        #[operator(CallMut)]# func invoke($mut self,x:i32)->R;
    };
    generic Read(T)=interface T { func read($self)->i32; };
    func<T:Read> needs(x:T) {}";

fn check(body: &str, valid: bool) {
    let ast = analyze(&format!("{INVOKE} {body}"));
    assert!(ast.symbols.instances.functions.is_empty());
    let errors = ast.config.error_handle();
    assert_eq!(errors.is_empty(), valid, "{body}: {errors:?}");
}

#[test]
fn opaque_call_results_cannot_supply_undeclared_capabilities() {
    for (operation, valid) in [
        ("f(1).absent();", false),
        ("f(1).x;", false),
        ("val x = f(1) + 1;", false),
        ("needs(f(1));", false),
        ("val x = f(1);", true),
    ] {
        check(
            &format!("func<F:Invoke<std::meta::return_of<F>>> probe(var f:F) {{ {operation} }}"),
            valid,
        );
    }
}

#[test]
fn explicit_output_projections_reuse_the_bound_call_signature() {
    for (op, valid) in [
        ("x.read();", true),
        ("x.absent();", false),
        ("needs(x);", true),
    ] {
        check(
            &format!("func<F:Invoke<R>,R:Read> probe(x:std::meta::return_of<F>) {{ {op} }}"),
            valid,
        );
    }
}

#[test]
fn result_constraints_must_hold_in_every_branch() {
    for (clause, op, valid) in [
        ("Numeric(Output<F>)", "val x = f(1)+1;", true),
        ("Numeric(Output<F>)", "needs(f(1));", false),
        ("Read(Output<F>)", "f(1).read();", true),
        ("Read(Output<F>)", "needs(f(1));", true),
        (
            "Read(Output<F>) || Numeric(Output<F>)",
            "f(1).read();",
            false,
        ),
        (
            "Read(Output<F>) || Numeric(Output<F>)",
            "val x = f(1)+1;",
            false,
        ),
    ] {
        check(
            &format!(
                "using Output = std::meta::return_of;
             generic Numeric(T)=std::meta::is_integer(T) || std::meta::is_float(T);
             generic Transform(F)=Invoke(F,Output<F>) && ({clause});
             func<F:Transform> probe(var f:F) {{ {op} }}"
            ),
            valid,
        );
    }
}

#[test]
fn projected_results_follow_the_same_contract_at_instantiation() {
    for (result, valid) in [("i32", true), ("bool", false)] {
        let ast = analyze(&format!(
            "{INVOKE}
             generic Numeric(T)=std::meta::is_integer(T) || std::meta::is_float(T);
             generic Transform(F)=Invoke(F,std::meta::return_of<F>) && Numeric(std::meta::return_of<F>);
             func<F:Transform> probe(var f:F) {{val y=f(1)+1;}}
             func caller() {{probe((x:i32)->{result} {{return {};}});}}",
            if valid {"x"} else {"true"}
        ));
        let errors = ast.config.error_handle();
        assert_eq!(errors.is_empty(), valid, "{result}: {errors:?}");
    }
}

#[test]
fn union_injection_compares_projection_owners_across_distinct_type_entries() {
    for (owner, valid) in [("F", true), ("G", false)] {
        check(
            &format!(
                "union Maybe<T> = T | bool;
                 func<F:Invoke<std::meta::return_of<F>>,G:Invoke<std::meta::return_of<G>>>
                 probe(var f:F) -> Maybe<std::meta::return_of<{owner}>> {{ return f(1); }}"
            ),
            valid,
        );
    }
}
