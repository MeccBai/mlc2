use super::*;

#[test]
fn resource_units_move_recursively() {
    valid(
        "unit Inner { pub p:res $mut i32; }; unit Outer { pub inner:Inner; }; func consume(x:Outer) {} func f(p:res $mut i32) { var x = Outer{Inner{p}}; consume(x); }",
    );
    valid(
        "unit U { pub p:res $mut i32; }; func f(p:res $mut i32) { var x = U{p}; var q:res = x.p; }",
    );
    assert!(
        build("unit U {}; impl U { pub func deconstruct($self) {} }")
            .config
            .is_poisoned()
    );
}

#[test]
fn bare_res_infers_owned_type_and_still_requires_a_resource() {
    valid("func f(p:res $mut i32) { var q:res = p; q[0] = 1; }");
    for source in [
        "func f(p:$mut i32) { var q:res = p; }",
        "func f() { var q:res = 1; }",
        "func f(p:res) {}",
        "func f() -> res {}",
    ] {
        assert!(build(source).config.is_poisoned(), "{source}");
    }
}

#[test]
fn return_can_transfer_a_resource() {
    valid("func f(p:res $mut i32) -> res $mut i32 { return p; }");
}
