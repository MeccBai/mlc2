use super::*;

#[test]
fn moving_a_resource_union_clears_its_original_slot() {
    let ir = emit(
        "union Value = i32 | res $mut i32; func take(x:Value)->Value { return x; }",
        "move-union-zero",
    );
    let (load, slot) = ir
        .lines()
        .find_map(|line| {
            let (load, slot) = line.trim().split_once(", ptr ")?;
            (load.contains(" = load ") && load.contains("Value")).then_some((load, slot))
        })
        .expect("load of the source Union");
    let ty = load.split_once(" = load ").unwrap().1;
    assert!(
        ir.contains(&format!("store {ty} zeroinitializer, ptr {slot}")),
        "{ir}"
    );
}

#[test]
fn generated_unit_destructors_are_recursive_public_and_emitted_once() {
    let ir = emit(
        "unit Inner { pub p:res $mut i32; }; unit Outer { pub inner:Inner; }; func consume(x:Outer) {} func f(p:res $mut i32) { var x = Outer{Inner{p}}; consume(x); }",
        "unit-deconstruct",
    );
    assert_eq!(ir.matches("define linkonce_odr void").count(), 2);
    assert!(ir.contains("Outer::deconstruct"));
    assert!(ir.contains(" = comdat any"));
    for definition in ir
        .lines()
        .filter(|line| line.starts_with("define linkonce_odr void "))
    {
        let name = definition
            .strip_prefix("define linkonce_odr void ")
            .unwrap()
            .split("(ptr")
            .next()
            .unwrap();
        let group = format!("${}", &name[1..]);
        assert!(
            definition.contains(&format!(" comdat({group})")),
            "{definition}"
        );
        assert!(ir.contains(&format!("{group} = comdat any")));
    }
    assert!(ir.contains("Inner::deconstruct"));
    assert!(ir.contains("zeroinitializer"));
    assert!(ir.contains("call void @\"free\""));
}

#[test]
fn forward_unit_members_and_generic_instances_receive_complete_destructors() {
    let ir = emit(
        "unit Outer { pub first:res $mut i32; pub inner:Inner; }; unit Inner { pub p:res $mut i32; }; unit Box<T> { pub value:T; }; func f(a:res $mut i32,b:res $mut i32,c:res $mut i32) { var x = Outer{a,Inner{b}}; var y = Box<res $mut i32>{c}; }",
        "forward-generic-deconstruct",
    );
    assert_eq!(ir.matches("define linkonce_odr void").count(), 3);
    let outer = ir
        .split("define linkonce_odr void ")
        .find(|body| {
            body.lines()
                .next()
                .is_some_and(|line| line.contains("Outer::deconstruct"))
        })
        .unwrap()
        .split("}\n")
        .next()
        .unwrap();
    assert!(outer.contains("Inner::deconstruct"));
    assert!(outer.contains("call void @\"free\""));
}

#[test]
fn resource_arrays_and_array_members_are_destroyed_recursively() {
    let ir = emit(
        "unit Outer { pub items:[Inner:2]; }; unit Inner { pub p:res $mut i32; }; func f(a:res $mut i32,b:res $mut i32) { var x = Outer{[Inner{a},Inner{b}]}; var moved:res = x; }",
        "array-deconstruct",
    );
    assert_eq!(ir.matches("define linkonce_odr void").count(), 2);
    assert!(ir.contains("i64 1"));
    assert!(ir.contains("i64 0"));
}
