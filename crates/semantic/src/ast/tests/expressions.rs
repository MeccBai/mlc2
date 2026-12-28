use super::*;
use crate::ast::ops::*;
use crate::ast::{
    statement::Statement,
    types::{self, ValueType},
};

valid_case!(
    fixed_byte_array_accepts_short_string,
    "func main() { var text:[i8:20] = \"hello world\"; text[19] = 0; }"
);
valid_case!(
    fixed_nested_arrays,
    "func main() { var matrix:[[i32:2]:2] = [[1,2],[3,4]]; }"
);
semantic_case!(
    fixed_byte_array_rejects_oversized_string,
    "func main() { var text:[i8:3] = \"hello\"; }"
);
semantic_case!(
    string_requires_byte_array,
    "func main() { var text:[i16:20] = \"hello\"; }"
);
semantic_case!(
    string_capacity_counts_utf8_bytes,
    "func main() { var text:[i8:1] = \"你\"; }"
);

valid_case!(
    arithmetic_and_parentheses,
    "func main() { var a = 1 + 2 * (3 - 4); var b = -a; var c = a / 2 % 3; }"
);
valid_case!(
    bitwise_and_shift_operators,
    "import std::bit; func main() { var a = std::bit::or(std::bit::shl(1, 2), std::bit::xor(std::bit::and(4, 3), 5)); var b = std::bit::not(a); var c = std::bit::shr(b, cast<u32>(1)); }"
);
valid_case!(
    comparison_and_logical_operators,
    "func main() { var a = (1 < 2) && (3 >= 2); var b = !a || false; var c = 1 != 2; }"
);
valid_case!(
    array_and_string_initialization,
    "func main() { var a = [1,2,3]; var first = a[0]; var text:[i8:5] = \"hello\"; var ch = text[1]; }"
);
valid_case!(
    multidimensional_array_access,
    "func main() { var grid = [[1,2],[3,4]]; var value = grid[0][1]; }"
);
valid_case!(
    reference_and_explicit_mutable_reference,
    "func main() { var a = 1; var p:$i32 = @a; var q:$mut i32 = @mut a; var b = $p; var c = $q; }"
);
valid_case!(
    reference_to_immutable_value,
    "func main() { val a = 1; var p:$i32 = @a; var value = $p; }"
);
valid_case!(
    nested_reference,
    "func main() { var a = 1; var p:$i32 = @a; var q:$$i32 = @p; var value = $$q; }"
);
valid_case!(
    direct_and_indirect_member_access,
    "unit Point { pub x:i32; }; func main() { var p = Point{1}; var r = @p; var direct = p.x; var indirect = r->x; }"
);
valid_case!(
    plain_function_and_nested_calls,
    "func identity(x:i32) -> i32 { return x; } func main() { var a = identity(identity(1)); }"
);
valid_case!(
    pipeline_free_function,
    "func identity(x:i32) -> i32 { return x; } func main() { var value = 1 | identity | identity; }"
);
valid_case!(
    pipeline_argument_group,
    "func add(a:i32,b:i32) -> i32 { return a + b; } func main() { var value = {1,2} | add; }"
);

semantic_case!(unknown_variable, "func main() { var a = missing; }");
semantic_case!(unknown_function, "func main() { missing(); }");
semantic_case!(
    unknown_member,
    "unit Point { x:i32; }; func main() { var p = Point{1}; var x = p.missing; }"
);
semantic_case!(
    indirect_access_requires_reference,
    "unit Point { x:i32; }; func main() { var p = Point{1}; var x = p->x; }"
);
semantic_case!(
    index_requires_array,
    "func main() { var a = 1; var x = a[0]; }"
);
semantic_case!(
    index_requires_integer,
    "func main() { var a = [1,2]; var x = a[true]; }"
);
semantic_case!(
    dereference_requires_reference,
    "func main() { var a = 1; var b = $a; }"
);
semantic_case!(
    mutable_reference_rejects_val,
    "func main() { val a = 1; var p = @mut a; }"
);
semantic_case!(
    mutable_reference_rejects_literal,
    "func main() { var p = @mut 1; }"
);
semantic_case!(
    const_rejects_function_call,
    "func value() -> i32 { return 1; } func main() { const a = value(); }"
);
semantic_case!(
    explicit_type_rejects_bool_integer_mismatch,
    "func main() { var a:i32 = true; }"
);

syntax_case!(
    member_pipeline_is_forbidden,
    "func main() { var a = 1 | object.method(); }"
);
syntax_case!(
    empty_index_is_forbidden,
    "func main() { var a = [1]; var value = a[]; }"
);

#[test]
fn variable_value_qualifiers_survive_source_to_ast() {
    let ast = valid("func main() { var a = 1; val b = 2; const c = 3; }");
    for (statement, expected) in
        main_body(&ast)
            .iter()
            .zip([ValueType::Flex, ValueType::Final, ValueType::Constant])
    {
        let Statement::VariableDecl(variable, _) = statement else {
            panic!("variable expected");
        };
        assert_eq!(
            variable.var_type.is_immutable(&ast.symbols.types),
            expected != ValueType::Flex
        );
        assert_eq!(variable.is_constant(), expected == ValueType::Constant);
    }
    assert_eq!(main_body(&ast).len(), 3);
}

#[test]
fn typed_initializer_preserves_resolved_target() {
    let ast = valid("unit Point { pub x:i32; }; func main() { var point = Point{1}; }");
    let Statement::VariableDecl(variable, _) = &main_body(&ast)[0] else {
        panic!("variable expected");
    };
    let crate::ast::linear::OperandSource::Aggregate { owner, values, .. } =
        initializer(&main_body(&ast)[0])
    else {
        panic!("typed initializer expected");
    };
    assert_eq!(*owner, variable.var_type);
    assert_eq!(values.len(), 1);
}

#[test]
fn native_str_bindings_distinguish_immutability_and_constantness() {
    let ast = valid(
        r#"func main(){var inferred="中\0文";val typed:str=inferred;const empty:str="";const length:u64=str::len("中\0文");}"#,
    );
    for (statement, constant) in main_body(&ast)[..3].iter().zip([false, false, true]) {
        let Statement::VariableDecl(variable, _) = statement else {
            panic!("variable expected")
        };
        assert!(matches!(
            ast.symbols
                .types
                .get(variable.var_type)
                .unqualified(&ast.symbols.types),
            types::CompileType::Str
        ));
        assert_eq!(variable.var_type.is_immutable(&ast.symbols.types), true);
        assert_eq!(variable.is_constant(), constant);
    }
    assert_eq!(scalar_initializer(&main_body(&ast)[3]).value, "7");

    valid(
        r#"func main(){var bytes:[i8:1]="a";var text:mut str=str::mut_from_parts(@mut bytes[0],1);text=str::mut_view(text,0,1);}"#,
    );
    valid(
        r#"unit Text {pub value:mut str;};func main(){var bytes:[i8:1]="a";var text=Text{str::mut_from_parts(@mut bytes[0],1)};text.value=str::mut_view(text.value,0,1);}"#,
    );
    invalid_semantics(
        r#"unit Text {pub value:str;};func main(){var text=Text{"a"};text.value="b";}"#,
    );
}

#[test]
fn immutable_bindings_and_constant_bindings_share_types_but_not_constantness() {
    let ast =
        valid("func runtime()->i32{return 7;}func main(){val a=runtime();const b=7;val c=7;}");
    let variables = main_body(&ast)
        .iter()
        .map(|statement| {
            let Statement::VariableDecl(variable, _) = statement else {
                panic!("variable expected")
            };
            variable
        })
        .collect::<Vec<_>>();
    assert_eq!(variables[0].var_type, variables[1].var_type);
    assert_eq!(variables[1].var_type, variables[2].var_type);
    for (variable, constant) in variables.iter().zip([false, true, false]) {
        assert!(variable.var_type.is_immutable(&ast.symbols));
        assert_eq!(variable.is_constant(), constant);
    }
    assert!(matches!(
        initializer(&main_body(&ast)[0]),
        crate::ast::linear::OperandSource::Call { .. }
    ));
    assert_eq!(scalar_initializer(&main_body(&ast)[2]).value, "7");
}

semantic_case!(
    immutable_binding_does_not_satisfy_const_initializer,
    "func main(){val a=1;const b=a;}"
);

semantic_case!(
    immutable_reference_does_not_make_its_contents_constant,
    "func main(){val a=1;val p=@a;const b=$p;}"
);

#[test]
fn mixed_precedence_comparison_infers_boolean_result() {
    valid("func verify(n:i32) -> bool { var result = n + 2 == 3; return result; }");
}

valid_case!(
    own_interfaces_can_initialize_private_fields,
    "unit P{pub x:i32;y:i32;}; impl P { pub func new()->P{return P{1,2};} pub func copy($self)->P{return {self->x,self->y};} } func main(){var p=P::new();p.copy();}"
);
semantic_case!(
    plain_function_cannot_initialize_private_fields,
    "unit P{pub x:i32;y:i32;}; func main(){var p=P{1,2};}"
);
semantic_case!(
    foreign_interface_cannot_initialize_private_fields,
    "unit P{x:i32;}; unit Q{}; impl Q { func make()->P{return {1};} }"
);
