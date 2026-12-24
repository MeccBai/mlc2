use super::*;

fn check(definition: &str, expected: &[&str]) {
    let source = format!("import std::meta; using _ = std::meta::Tuple; {definition}");
    let ast = analyze(&source);
    assert!(ast.symbols.instances.functions.is_empty());
    let errors = &ast.config.error_handle().errors;
    assert_eq!(errors.len(), expected.len(), "{definition}: {errors:?}");
    for message in expected {
        assert!(
            format!("{errors:?}").contains(message),
            "{definition}: {errors:?}"
        );
    }
}

#[test]
fn tuple_positions_are_checked_before_specialization() {
    check(
        "func<T> enumerate(x:T) -> Tuple<u64,T> {return std::meta::Tuple<u64,T>{true,x};}",
        &["Expected `u64`, found `bool`"],
    );
    check(
        "func<A,B> zip(a:A,b:B) -> Tuple<A,B> {return Tuple<A,B>{b,a};}",
        &["Expected `A`, found `B`"],
    );
    check(
        "func<A,B> zip(a:A,b:A) -> Tuple<A,B> {return Tuple<A,B>{a,b};}",
        &["Expected `B`, found `A`"],
    );
    check(
        "func<A,B> zip(a:A,b:B) -> Tuple<A,B> {return Tuple<A,B>{a,b};}",
        &[],
    );
}

#[test]
fn tuples_share_nested_aggregate_and_numeric_checks() {
    check(
        "func<T> nested(x:T) {val pair = Tuple<bool,Tuple<u64,T>>{true,Tuple{false,x}};}",
        &["Expected `u64`, found `bool`"],
    );
    check(
        "func<T> widen(x:T,n:i32) {val pair = Tuple<i64,T>{n,x};}",
        &[],
    );
    check(
        "func<T> arity(x:T) {val pair = Tuple<i32,T>{1};}",
        &["Expected 2 initializer values, found 1"],
    );
}

#[test]
fn a_symbolic_tuple_pack_has_no_fixed_width() {
    check(
        "func<T:std::meta::Types> probe() {val row = Tuple<T>{};}",
        &[],
    );
    check(
        "unit End {} union Step<T> = T ? End;
         generic HasItem(T) = interface T { using Item; };
         generic Items(P:std::meta::Types) = all(P, HasItem);
         func<I:Items> project(row:Tuple<I::Item>)->Step<Tuple<I::Item>> {
             return row;
         }",
        &[],
    );
}

#[test]
fn projected_packs_require_each_element_to_supply_the_member() {
    check(
        "unit<I:std::meta::Types> Rows { pub using Item = Tuple<I::Absent>; }",
        &["Missing associated type requirement"],
    );
    for (bound, member, valid) in [
        ("std::meta::Types", "Item", false),
        ("Rows", "Item", true),
        ("Rows", "Absent", false),
        ("Partial", "Item", false),
        ("Every", "Item", true),
    ] {
        check(
            &format!(
                "generic HasItem(I) = interface I {{using Item;}};
                 generic Other(I) = interface I {{using Other;}};
                 generic Rows(P:std::meta::Types) = all(P, HasItem);
                 generic Partial(P:std::meta::Types) = all(P, HasItem) || all(P, Other);
                 generic Every(P:std::meta::Types) = Rows(P) || (Rows(P) && all(P, Other));
                 func<I:{bound}> project(row:Tuple<I::{member}>) {{}}"
            ),
            if valid {
                &[]
            } else {
                &["Missing associated type requirement"]
            },
        );
    }
    check(
        "generic HasItem(I) = interface I {using Item;};
         generic Rows(P:std::meta::Types) = all(P, HasItem);
         func<I:Rows> project() { val row = Tuple<I::Absent>{}; }",
        &["Missing associated type requirement"],
    );
}

#[test]
fn forwarding_a_pack_requires_the_declared_element_contract() {
    for (binding, valid) in [("Rows", true), ("std::meta::Types", false)] {
        check(
            &format!(
                "generic HasItem(I) = interface I {{using Item;}};
                 generic Rows(P:std::meta::Types) = all(P, HasItem);
                 func<P:Rows> consume() {{}}
                 func<I:{binding}> forward() {{ consume<I>(); }}"
            ),
            if valid {
                &[]
            } else {
                &["Generic argument must satisfy"]
            },
        );
    }
}

#[test]
fn a_union_payload_uses_the_tuple_field_types() {
    for (values, expected) in [("a,b", &[][..]), ("b,a", &["Expected `A`, found `B`"][..])] {
        check(
            &format!(
                "unit End {{}} union Step<T> = T ? End;
                 func<A,B> zip(a:A,b:B) -> Step<Tuple<A,B>> {{return Tuple<A,B>{{{values}}};}}"
            ),
            expected,
        );
    }
}
