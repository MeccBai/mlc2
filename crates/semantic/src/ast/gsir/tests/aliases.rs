use super::analyze;

fn check(source: &str, valid: bool) {
    let ast = analyze(&format!(
        "import std::meta; using _ = std::meta::Tuple; {source}"
    ));
    let errors = ast.config.error_handle();
    assert_eq!(errors.is_empty(), valid, "{source}: {errors:?}");
}

#[test]
fn associated_alias_checks_public_projection_and_signature() {
    for (member, result, valid) in [
        ("pub using Item = i32;", "i32", true),
        ("using Item = i32;", "i32", false),
        ("", "i32", false),
        ("pub using Item = bool;", "i32", false),
        ("pub using Item = i32;", "bool", false),
    ] {
        check(
            &format!(
                "generic Reader(T)=interface T {{
            using R = T::Item;
            func read($self)->R;
        }} && R == i32;
        unit Cell {{ {member} }}
        impl Cell {{
            pub func read($self)->{result} {{return {};}}
        }}
        func<T:Reader> probe(t:T)->T::Item {{return t.read();}}
        func test(){{probe(Cell{{}});}}",
                if result == "i32" { "1" } else { "true" }
            ),
            valid,
        );
    }
}

#[test]
fn nested_unused_rhs_still_requires_public_item() {
    for (member, valid) in [
        ("pub using Item=i32;", true),
        ("using Item=i32;", false),
        ("", false),
    ] {
        check(
            &format!(
                "generic Has(T)=interface T {{using Pair=Tuple<T::Item,bool>;}}
            unit Cell {{ {member} }}
            func<T:Has> probe(t:T){{}}
            func test(){{probe(Cell{{}});}}"
            ),
            valid,
        );
    }
}

#[test]
fn names_follow_order_and_branch_intersection() {
    for (expr, valid) in [
        (
            "interface T {using A=i32; using R=Tuple<A,bool>;} && R == Tuple<i32,bool>",
            true,
        ),
        ("interface T {using R=i32; using R=bool;}", false),
        ("interface T {using T=i32;}", false),
        ("interface T {using R=A; using A=i32;}", false),
        (
            "(interface T {using R=Tuple<T,bool>;} || interface T {using R=Tuple<T,bool>;}) && R == Tuple<T,bool>",
            true,
        ),
        (
            "(interface T {using R=i32;} || interface T {using R=bool;}) && R == i32",
            false,
        ),
        (
            "(interface T {using R=i32;} || T == bool) && R == i32",
            false,
        ),
    ] {
        check(&format!("generic Test(T)=({expr});"), valid);
    }
}

#[test]
fn branch_aliases_compare_nested_types_without_locations() {
    let left = "func('0 $T, [Boxed<3>::Item:N], res<Policy, $mut T>, ...)->'0 $T";
    for (right, valid) in [
        (left.to_owned(), true),
        (left.replace("'0", "'1"), false),
        (left.replace("3", "4"), false),
        (left.replace("Item", "Other"), false),
        (left.replace(":N", ":M"), false),
        (left.replace("$mut", "$"), false),
        (left.replace(", ...", ""), false),
    ] {
        check(
            &format!(
                "generic Test(T) = (interface T {{using R={left};}} ||
                               interface T {{using R={right};}}) && R == R;"
            ),
            valid,
        );
    }
}

#[test]
fn projecting_a_reference_differs_from_referencing_a_projection() {
    // Both expansions print as $T::Item, but the outer constructors differ.
    check(
        "generic Test(T) = (interface T {using A=$T; using R=A::Item;} ||
                            interface T {using R=$T::Item;}) && R == R;",
        false,
    );
}

#[test]
fn projected_result_flows_into_other_capabilities() {
    for (result, valid) in [("i32", true), ("bool", false)] {
        check(
            &format!(
                "generic Numeric(T)=std::meta::is_integer(T) || std::meta::is_float(T);
            generic Transform(F)=interface F {{
                using R=std::meta::return_of<F,i32>;
                #[operator(CallMut)]# func invoke($mut self,x:i32)->R;
            }} && Numeric(R);
            func<F:Transform> probe(var f:F) {{val y=f(1)+1;}}
            func caller() {{probe((x:i32)->{result} {{return {};}});}}",
                if valid { "x" } else { "true" }
            ),
            valid,
        );
    }
}

#[test]
fn alias_of_a_short_associated_name_keeps_its_owner() {
    check(
        "generic Reader(T)=interface T {using Item; using R=Item;} && R == i32;
           unit Cell {pub using Item=i32;}
           func<T:Reader> probe(t:T) {}
           func test(){probe(Cell{});}",
        true,
    );
}
