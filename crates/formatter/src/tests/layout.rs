use super::stable;

#[test]
fn signature_threshold_ignores_spaces_and_outer_delimiters() {
    let name = "x".repeat(26); // name + ':i32' = exactly 30.
    let output = stable(&format!("func f({name} : i32){{}}"));
    assert!(output.contains(&format!("f({name}: i32) {{")), "{output}");
    let name = "x".repeat(27);
    let output = stable(&format!("func f({name}:i32){{}}"));
    assert!(
        output.contains(&format!("f(\n    {name}: i32\n) {{")),
        "{output}"
    );
}

#[test]
fn function_parameters_and_call_arguments_expand_one_per_line() {
    let output = stable(
        "func f(first_argumentx:i32,second_argumentx:i32){g(first_argumentx,second_argumentx);}",
    );
    assert!(
        output.contains("f(\n    first_argumentx: i32,\n    second_argumentx: i32\n) {"),
        "{output}"
    );
    assert!(
        output.contains("g(\n        first_argumentx,\n        second_argumentx\n    );"),
        "{output}"
    );
}

#[test]
fn generics_use_ast_roles_without_changing_comparisons() {
    let source = "func<FirstLongParameter,SecondLongParameter> f(x:i32){if(x<3){x=std::bit::shr(x,1);}} unit<FirstLongParameter,SecondLongParameter> P{a:FirstLongParameter;b:SecondLongParameter;};";
    let output = stable(source);
    assert!(
        output.contains("func<\n    FirstLongParameter,\n    SecondLongParameter\n> f(x: i32) {"),
        "{output}"
    );
    assert!(output.contains("if (x < 3) {"), "{output}");
    assert!(output.contains("std::bit::shr(x, 1)"), "{output}");
    assert!(
        output.contains("unit<\n    FirstLongParameter,\n    SecondLongParameter\n> P {"),
        "{output}"
    );
}

#[test]
fn short_initializers_and_arrays_remain_inline() {
    let output = stable("func main(){var p=One{1,2,3};var a=[1,2,3];{1,2,3}|>one;}");
    assert!(output.contains("One {1, 2, 3};"), "{output}");
    assert!(output.contains("[1, 2, 3]"), "{output}");
    assert!(output.contains("{1, 2, 3} |> one;"), "{output}");
}

#[test]
fn initializers_pack_complete_elements_and_keep_nested_call_attached() {
    let output = stable(
        "func main(){add(One{aaaaaaaaaa,bbbbbbbbbb,cccccccccc,dddddddddd});var a=[aaaaaaaaaa,bbbbbbbbbb,cccccccccc,dddddddddd];{aaaaaaaaaa,bbbbbbbbbb,cccccccccc,dddddddddd}|>one;}",
    );
    assert!(
        output.contains(
            "add(One {\n        aaaaaaaaaa, bbbbbbbbbb,\n        cccccccccc, dddddddddd\n    });"
        ),
        "{output}"
    );
    assert!(
        output.contains(
            "var a = [\n        aaaaaaaaaa, bbbbbbbbbb,\n        cccccccccc, dddddddddd\n    ];"
        ),
        "{output}"
    );
    assert!(output.contains("\n    {\n        aaaaaaaaaa, bbbbbbbbbb,\n        cccccccccc, dddddddddd\n    } |> one;"), "{output}");
}

#[test]
fn union_members_attributes_and_trailing_punctuation() {
    let output = stable(
        "#[first]# #[second]# union<T,E> Result[Success<T>,Failed<E>,]; unit P{a:i32;b:i32;}; func main(){f(1,2,);var p=One{1,2,};}",
    );
    assert!(
        output.starts_with(
            "#[first]#\n#[second]#\nunion<T, E> Result[\n    Success<T>,\n    Failed<E>,\n];"
        ),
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
        "func f(first:i32,\n// param\nsecond:i32){var x:Box<Box<ReallyLongTypeName> > =g();var p=One{1,\n// element\n2};}",
    );
    stable("func main(){var a=[[aaaaaaaaaa,bbbbbbbbbb,cccccccccc],[1,2]];}");
    stable("func main(){for i in test_range(0, 3){if(i<1){}else if(i<2){}else{}}}");
}

#[test]
fn associated_calls_and_owner_type_arguments_use_list_layout() {
    let output = stable(
        "Owner<FirstLongTypeName,SecondLongTypeName>::func make(){} func main(){Owner<i32,bool>::make(first_argumentx,second_argumentx);}",
    );
    assert!(
        output.contains("Owner<\n    FirstLongTypeName,\n    SecondLongTypeName\n>::func make()"),
        "{output}"
    );
    assert!(
        output.contains(
            "Owner<i32, bool>::make(\n        first_argumentx,\n        second_argumentx\n    );"
        ),
        "{output}"
    );
}

#[test]
fn generic_constraints_and_const_argument_expressions_keep_their_own_delimiters() {
    let output = stable(
        "generic Requirement<FirstLongParameter,SecondLongParameter>{};func<T:Requirement<FirstLongTypeName,SecondLongTypeName>> f(){} func main(){g<(compute(first_argumentx,second_argumentx))>();}",
    );
    assert!(output.starts_with("generic Requirement<\n"), "{output}");
    assert!(output.contains("T: Requirement<\n"), "{output}");
    assert!(output.contains("compute(\n"), "{output}");
}

#[test]
fn macro_precheck_and_enum_payload_calls_use_list_layout() {
    let output = stable(
        "enum E(i32){One(compute(first_argumentx,second_argumentx))};macro func print!(args:std::meta::Args) pre plan=compute(first_argumentx,second_argumentx) check valid(first_argumentx,second_argumentx) {}",
    );
    assert_eq!(output.matches("compute(\n").count(), 2, "{output}");
    assert!(output.contains("check valid(\n"), "{output}");
}

#[test]
fn union_candidates_use_their_own_bracket_after_suffix_generics() {
    let output = stable("union U<const N:[i32:2]>[[i32:2], bool];");
    assert!(
        output.contains("[\n    [i32: 2],\n    bool\n];"),
        "{output}"
    );
}

#[test]
fn long_expressions_and_conditions_break_before_operators() {
    let output = stable(
        "func f(){var x=aaaaaaaaaaaa+bbbbbbbbbbbb*cccccccccccc-dddddddddddd;if(aaaaaaaaaaaa&&bbbbbbbbbbbb&&cccccccccccc){return;}}",
    );
    assert!(
        output.contains("aaaaaaaaaaaa + bbbbbbbbbbbb\n        * cccccccccccc - dddddddddddd"),
        "{output}"
    );
    assert!(
        output.contains("if (aaaaaaaaaaaa && bbbbbbbbbbbb\n        && cccccccccccc)\n    {"),
        "{output}"
    );
}

#[test]
fn long_access_chains_and_pipelines_break_before_the_separator() {
    let output = stable(
        "func f(){var x=receiver_name.field_name().other_field();var y=receiver_name |> first_operation |> second_operation;}",
    );
    assert!(
        output.contains("receiver_name.field_name()\n        .other_field()"),
        "{output}"
    );
    assert!(
        output.contains("receiver_name |> first_operation\n        |> second_operation"),
        "{output}"
    );
}

#[test]
fn macro_clauses_and_match_arms_use_their_own_layout() {
    let output = stable(
        "macro func f!(args:std::meta::Args) pre plan=make() check aaaaaaaaaaaa&&bbbbbbbbbbbb&&cccccccccccc {}func m(x:i32){match(x){0=>{return;},1=>{long_function_name_with_long_arguments(x);},_=>{return;}}}",
    );
    assert!(
        output.contains(
            "\npre plan = make()\ncheck aaaaaaaaaaaa && bbbbbbbbbbbb\n    && cccccccccccc"
        ),
        "{output}"
    );
    assert!(output.contains("0 => { return; },"), "{output}");
    assert!(output.contains("1 => {\n"), "{output}");
}

#[test]
fn const_argument_expression_and_function_return_wrap() {
    let output = stable(
        "func very_long_function_name()->VeryLongReturnType{}func main(){f<(aaaaaaaaaaaa+bbbbbbbbbbbb+cccccccccccc)>();}",
    );
    assert!(
        output.contains("very_long_function_name()\n    -> VeryLongReturnType"),
        "{output}"
    );
    assert!(
        output.contains("\n        + cccccccccccc")
            || output.contains("\n            + cccccccccccc"),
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
        r#"doc {
    summary: "Get the current element count.",
    returns: "The number of elements.",
}
api Vec < T >::func len($self) -> u64 {
    return self -> length;
}"#,
    );
    assert!(output.contains("api Vec<T>::func len($self)"), "{output}");
}

#[test]
fn operator_constraint_tags_stay_tight() {
    let output = stable(
        "generic Addable { std::generic::operator < Add > ; std::generic::min_bits < 8 > ; }",
    );
    assert!(
        output.contains("operator<Add>;") && output.contains("min_bits<8>;"),
        "{output}"
    );
}
