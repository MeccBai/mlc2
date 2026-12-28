use super::stable;

#[test]
fn signature_threshold_ignores_spaces_and_outer_delimiters() {
    let name = "x".repeat(44); // name + ':i32' = exactly 48.
    let output = stable(&format!("func f({name} : i32){{}}"));
    assert!(output.contains(&format!("f({name}: i32) {{")), "{output}");
    let name = "x".repeat(45);
    let output = stable(&format!("func f({name}:i32){{}}"));
    assert!(
        output.contains(&format!("f(\n    {name}: i32\n) {{")),
        "{output}"
    );
}

#[test]
fn function_parameters_and_call_arguments_expand_one_per_line() {
    let output = stable(
        "func f(first_argument_extended_x:i32,second_argument_extended_x:i32){g(first_argument_extended_x,second_argument_extended_x);}",
    );
    assert!(
        output.contains(
            "f(\n    first_argument_extended_x: i32,\n    second_argument_extended_x: i32\n) {"
        ),
        "{output}"
    );
    assert!(
        output.contains(
            "g(\n        first_argument_extended_x,\n        second_argument_extended_x\n    );"
        ),
        "{output}"
    );
}

#[test]
fn generics_use_ast_roles_without_changing_comparisons() {
    let source = "func<FirstLongGenericParameter,SecondLongGenericParameter> f(x:i32){if(x<3){x=std::bit::shr(x,1);}} unit<FirstLongGenericParameter,SecondLongGenericParameter> P{a:FirstLongGenericParameter;b:SecondLongGenericParameter;};";
    let output = stable(source);
    assert!(
        output.contains(
            "func<\n    FirstLongGenericParameter,\n    SecondLongGenericParameter\n> f(x: i32) {"
        ),
        "{output}"
    );
    assert!(output.contains("if (x < 3) {"), "{output}");
    assert!(output.contains("std::bit::shr(x, 1)"), "{output}");
    assert!(
        output.contains(
            "unit<\n    FirstLongGenericParameter,\n    SecondLongGenericParameter\n> P {"
        ),
        "{output}"
    );
}

#[test]
fn short_initializers_and_arrays_remain_inline() {
    let output = stable("func main(){var p=One{1,2,3};var a=[1,2,3];{1,2,3}|one;}");
    assert!(output.contains("One {1, 2, 3};"), "{output}");
    assert!(output.contains("[1, 2, 3]"), "{output}");
    assert!(output.contains("{1, 2, 3} | one;"), "{output}");
}

#[test]
fn initializers_pack_complete_elements_and_keep_nested_call_attached() {
    let output = stable(
        "func main(){add(One{aaaaaaaaaaaaaaaaaa,bbbbbbbbbbbbbbbbbb,cccccccccccccccccc,dddddddddddddddddd});var a=[aaaaaaaaaaaaaaaaaa,bbbbbbbbbbbbbbbbbb,cccccccccccccccccc,dddddddddddddddddd];{aaaaaaaaaaaaaaaaaa,bbbbbbbbbbbbbbbbbb,cccccccccccccccccc,dddddddddddddddddd}|one;}",
    );
    assert!(
        output.contains(
            "add(One {\n        aaaaaaaaaaaaaaaaaa, bbbbbbbbbbbbbbbbbb,\n        cccccccccccccccccc, dddddddddddddddddd\n    });"
        ),
        "{output}"
    );
    assert!(
        output.contains(
            "var a = [\n        aaaaaaaaaaaaaaaaaa, bbbbbbbbbbbbbbbbbb,\n        cccccccccccccccccc, dddddddddddddddddd\n    ];"
        ),
        "{output}"
    );
    assert!(output.contains("\n    {\n        aaaaaaaaaaaaaaaaaa, bbbbbbbbbbbbbbbbbb,\n        cccccccccccccccccc, dddddddddddddddddd\n    } | one;"), "{output}");
}

#[test]
fn union_members_attributes_and_trailing_punctuation() {
    let output = stable(
        "#[first]# #[second]# union<T,E> Result = Success<T> | Failed<E>; unit P{a:i32;b:i32;}; func main(){f(1,2,);var p=One{1,2,};}",
    );
    assert!(
        output.starts_with("#[first]#\n#[second]#\nunion<T, E> Result = Success<T> | Failed<E>;"),
        "{output}"
    );
    assert!(output.contains("f(1, 2,);"), "{output}");
    assert!(output.contains("One {1, 2,};"), "{output}");
}

#[test]
fn comments_and_nested_generic_closers_stay_stable() {
    let nested = stable("func main(){add(One{1,\n// nested\n2});}");
    assert!(nested.contains("add(One {\n"), "{nested}");
    stable(
        "func f(first:i32,\n// param\nsecond:i32){var x:Box<Box<ReallyLongConcreteTypeName> > =g();var p=One{1,\n// element\n2};}",
    );
    stable(
        "func main(){var a=[[aaaaaaaaaaaaaaaaaa,bbbbbbbbbbbbbbbbbb,cccccccccccccccccc],[1,2]];}",
    );
    stable("func main(){for i in test_range(0, 3){if(i<1){}else if(i<2){}else{}}}");
}

#[test]
fn associated_calls_and_owner_type_arguments_use_list_layout() {
    let output = stable(
        "impl Owner<FirstLongConcreteTypeName,SecondLongConcreteTypeName> { func make(){} } func main(){Owner<i32,bool>::make(first_argument_extended_x,second_argument_extended_x);}",
    );
    assert!(
        output.contains(
            "Owner<\n    FirstLongConcreteTypeName,\n    SecondLongConcreteTypeName\n> {\n    func make()"
        ),
        "{output}"
    );
    assert!(
        output.contains(
            "Owner<i32, bool>::make(\n        first_argument_extended_x,\n        second_argument_extended_x\n    );"
        ),
        "{output}"
    );
}

#[test]
fn generic_constraints_and_const_argument_expressions_keep_their_own_delimiters() {
    let output = stable(
        "generic Requirement<FirstLongGenericParameter,SecondLongGenericParameter>{};func<T:Requirement<FirstLongConcreteTypeName,SecondLongConcreteTypeName>> f(){} func main(){g<(compute(first_argument_extended_x,second_argument_extended_x))>();}",
    );
    assert!(output.starts_with("generic Requirement<\n"), "{output}");
    assert!(output.contains("T: Requirement<\n"), "{output}");
    assert!(output.contains("compute(\n"), "{output}");
}

#[test]
fn macro_precheck_and_enum_payload_calls_use_list_layout() {
    let output = stable(
        "enum E(i32){One(compute(first_argument_extended_x,second_argument_extended_x))};macro func print!(args:std::meta::Args) pre plan=compute(first_argument_extended_x,second_argument_extended_x) check valid(first_argument_extended_x,second_argument_extended_x) {}",
    );
    assert_eq!(output.matches("compute(\n").count(), 2, "{output}");
    assert!(output.contains("check valid(\n"), "{output}");
}

#[test]
fn union_array_candidate_after_suffix_generics() {
    let output = stable("union U<const N:[i32:2]> = [i32:2] | bool;");
    assert!(output.contains(" = [i32: 2] | bool;"), "{output}");
}

#[test]
fn long_expressions_and_conditions_break_before_operators() {
    let output = stable(
        "func f(){var x=aaaaaaaaaaaaaaaaaa+bbbbbbbbbbbbbbbbbb*cccccccccccccccccc-dddddddddddddddddd;if(aaaaaaaaaaaaaaaaaa&&bbbbbbbbbbbbbbbbbb&&cccccccccccccccccc){return;}}",
    );
    assert!(
        output.contains("aaaaaaaaaaaaaaaaaa + bbbbbbbbbbbbbbbbbb\n        * cccccccccccccccccc - dddddddddddddddddd"),
        "{output}"
    );
    assert!(
        output.contains(
            "if (aaaaaaaaaaaaaaaaaa && bbbbbbbbbbbbbbbbbb\n        && cccccccccccccccccc)\n    {"
        ),
        "{output}"
    );
}

#[test]
fn long_access_chains_and_pipelines_break_before_the_separator() {
    let output = stable(
        "func f(){var x=extended_receiver_name.field_name().other_field();var y=extended_receiver_name | first_operation | second_operation;}",
    );
    assert!(
        output.contains("extended_receiver_name.field_name()\n        .other_field()"),
        "{output}"
    );
    assert!(
        output.contains("extended_receiver_name | first_operation\n        | second_operation"),
        "{output}"
    );
}

#[test]
fn macro_clauses_and_match_arms_use_their_own_layout() {
    let output = stable(
        "macro func f!(args:std::meta::Args) pre plan=make() check aaaaaaaaaaaaaaaaaa&&bbbbbbbbbbbbbbbbbb&&cccccccccccccccccc {}func m(x:i32){match(x){0=>{return;},1=>{long_function_name_with_extra_long_arguments_here(x);},_=>{return;}}}",
    );
    assert!(
        output.contains(
            "\npre plan = make()\ncheck aaaaaaaaaaaaaaaaaa && bbbbbbbbbbbbbbbbbb\n    && cccccccccccccccccc"
        ),
        "{output}"
    );
    assert!(output.contains("0 => { return; },"), "{output}");
    assert!(output.contains("1 => {\n"), "{output}");
}

#[test]
fn const_argument_expression_and_function_return_wrap() {
    let output = stable(
        "func extremely_long_function_name()->VeryLongReturnType{}func main(){f<(aaaaaaaaaaaaaaaaaa+bbbbbbbbbbbbbbbbbb+cccccccccccccccccc)>();}",
    );
    assert!(
        output.contains("extremely_long_function_name()\n    -> VeryLongReturnType"),
        "{output}"
    );
    assert!(
        output.contains("\n        + cccccccccccccccccc")
            || output.contains("\n            + cccccccccccccccccc"),
        "{output}"
    );
}

#[test]
fn prefix_operators_stay_attached_and_comments_are_standalone() {
    let output = stable("func f(){var p=@ mut x;\n// Read the pointer.\nvar y=$ p;var z=! flag;}");
    assert!(
        output.contains("@mut x;\n    // Read the pointer.\n    var y = $p;"),
        "{output}"
    );
    assert!(output.contains("var z = !flag;"), "{output}");
    assert!(matches!(
        super::format("func f() {} // trailing"),
        Err(super::FormatError::Lexical(_))
    ));
}

#[test]
fn generic_macro_packs() {
    let text = stable(
        "macro<T> func<U> first!($self,args:std::meta::Pack<U>)->U{static for arg in args{return arg;}}macro func<T> same!(v:T)->T{return v;}func main(){same!<i32>(1);}",
    );
    assert!(
        text.contains("macro<T> func<U> first!")
            && text.contains("macro func<T> same!")
            && text.contains("same!<i32>(1)"),
        "{text}"
    );
}

#[test]
fn documented_generic_method_owner_is_tight() {
    let output = stable(
        r#"impl Vec < T > { doc {
    summary: "Get the current element count.",
    returns: "The number of elements.",
}
api func len($self) -> u64 {
    return self -> length;
} }"#,
    );
    assert!(output.starts_with("impl Vec<T> {\n    doc {"), "{output}");
    assert!(output.contains("api func len($self)"), "{output}");
}

#[test]
fn operator_constraint_tags_stay_tight() {
    let output = stable("generic Addable { generic_operator < Add > ; generic_min_bits < 8 > ; }");
    assert!(
        output.contains("operator<Add>;") && output.contains("min_bits<8>;"),
        "{output}"
    );
}

#[test]
fn anonymous_functions_keep_their_blocks_inside_calls() {
    let output = stable(
        r#"func main(){
val inner=std::lambda((base:i32,x:i32)->i32{return base+x;},std::tuple!(10));
val outer=std::lambda(


func<F:std::Callable<i32,i32>>(f:F,x:i32)->i32{return f(x)*2;},std::tuple!(inner));
}
func after(){}"#,
    );
    assert!(
        output.contains("std::lambda(\n        func<F: std::Callable<i32, i32>>"),
        "{output}"
    );
    assert!(
        output.contains(
            "-> i32 {\n            return f(x) * 2;\n        },\n        std::tuple!(inner)"
        ),
        "{output}"
    );
    assert!(
        output.contains("-> i32 {\n            return base + x;"),
        "{output}"
    );
    assert!(output.contains("}\n\n\nfunc after"), "{output}");
}

#[test]
fn conditional_union_bindings_keep_if_syntax() {
    let output = stable(
        "func f(v:Value){if val x:Box<i32> = @mut v{$x=1;}else if var y:i32=v{y+=1;}else{return;}}",
    );
    assert!(output.contains("if val x: Box<i32> = @mut v {"), "{output}");
    assert!(output.contains("} else if var y: i32 = v {"), "{output}");
}
