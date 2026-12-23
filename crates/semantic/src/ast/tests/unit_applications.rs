use super::*;
use crate::ast::ops::*;
use crate::ast::{
    statement::Statement,
    types::{CompileType, ValueType},
};

#[test]
fn ordinary_units_reject_recursive_value_layouts_without_use_sites() {
    use crate::diagnostic::error::{CompileError, IllegalUseError};
    for (source, closing_unit) in [
        ("unit K { item:K; };", "K"),
        ("unit K { item:One; }; unit One { item:K; };", "One"),
        ("unit K { item:[K:1]; };", "K"),
    ] {
        let ast = invalid_semantics(source);
        let start = source.find(&format!("unit {closing_unit} {{")).unwrap() + "unit ".len();
        assert!(ast.config.error_handle().errors.contains(&ErrorInfo::new(
            CompileError::IllegalUse(IllegalUseError::RecursiveUnitLayout),
            (start..start + closing_unit.len()).into(),
        )));
    }
    valid("unit K { item:One; }; unit One { item:$K; };");
}

fn concrete_signature(source: &str, expected: &str) -> AnalyzedAst {
    let ast = valid(source);
    let instance = ast.symbols.instances.functions.values().next().unwrap();
    let symbol = ast.symbols.functions.get(instance.symbol);
    let expected = ast
        .symbols
        .types
        .get_by_name(&ast.config.symbol_name(expected))
        .unwrap();
    assert_eq!(symbol.params[0].0, expected);
    assert_eq!(symbol.ret_type, Some(expected));
    ast
}

#[test]
fn empty_unit_keeps_unused_generic_argument_until_specialization() {
    concrete_signature(
        "unit Tag<T> {}; func<T> same(a:Tag<T>) -> Tag<T> { return a; } func main() { var result = same<i32>(Tag<i32>{}); }",
        "Tag<i32>",
    );
}

#[test]
fn nested_application_produces_canonical_concrete_type() {
    concrete_signature(
        "unit Box<T> { pub value:T; }; func<T> same(a:Box<Box<T> >) -> Box<Box<T> > { return a; } func main() { var result = same<i32>(Box<Box<i32> >{Box<i32>{1}}); }",
        "Box<::Box<i32>>",
    );
}

#[test]
fn reference_argument_produces_canonical_concrete_type() {
    concrete_signature(
        "unit Box<T> { pub value:T; }; func<T> same(a:Box<$T>) -> Box<$T> { return a; } func main() { var x = 1; var result = same<i32>(Box<$i32>{@x}); }",
        "Box<$i32>",
    );
}

#[test]
fn independent_parameters_are_not_confused() {
    concrete_signature(
        "unit Pair<A,B> { pub first:A; pub second:B; }; func<T,U> same(a:Pair<U,T>) -> Pair<U,T> { return a; } func main() { var result = same<i32,bool>(Pair<bool,i32>{true,1}); }",
        "Pair<bool,i32>",
    );
}

#[test]
fn unit_keeps_parameter_until_the_argument_is_inferred() {
    concrete_signature(
        "unit Box<T> { pub value:T; }; func<T> same(a:Box<T>) -> Box<T> { return a; } func main() { var result = same(Box<i32>{1}); }",
        "Box<i32>",
    );
}

semantic_case!(
    concrete_application_checks_member_type_after_substitution,
    "unit Box<T> { pub value:T; }; func<T> make() { var box = Box<T>{true}; } func main() { make<i32>(); }"
);

#[test]
fn nested_generic_unit_members_are_specialized() {
    let ast = concrete_signature(
        "unit Box<T> { pub value:T; }; unit Outer<T> { pub box:Box<T>; }; func<T> same(a:Outer<T>) -> Outer<T> { return a; } func main() { var result = same<i32>(Outer<i32>{Box<i32>{1}}); }",
        "Outer<i32>",
    );
    let outer = ast
        .symbols
        .types
        .get_by_name(&ast.config.symbol_name("Outer<i32>"))
        .unwrap();
    let boxed = ast
        .symbols
        .types
        .get_by_name(&ast.config.symbol_name("Box<i32>"))
        .unwrap();
    let CompileType::Unit(unit) = ast.symbols.types.get(outer) else {
        panic!("unit expected");
    };
    assert_eq!(unit.members[0].member_type, boxed);
}

#[test]
fn body_locals_and_uses_share_concrete_unit_instance() {
    let ast = valid(
        "import std::meta;
         generic Copy(T) = std::meta::copy_able(T);
         unit Box<T> { pub value:T; };
         func<T:Copy> same(a:Box<T>) -> Box<T> {
             var local:Box<T> = a;
             val frozen:Box<T> = local;
             return local;
         }
         func main() { var result = same<i32>(Box<i32>{1}); }",
    );
    let instance = ast.symbols.instances.functions.values().next().unwrap();
    let concrete = ast
        .symbols
        .types
        .get_by_name(&ast.config.symbol_name("Box<i32>"))
        .unwrap();
    let Statement::VariableDecl(local, _) = &instance.body[0] else {
        panic!("local expected");
    };
    assert_eq!(local.var_type, concrete);
    let Statement::VariableDecl(frozen, _) = &instance.body[1] else {
        panic!("val expected");
    };
    assert_eq!(frozen.var_type.is_immutable(&ast.symbols.types), true);
    let Statement::ReturnBlock(ret) = &instance.body[2] else {
        panic!("return expected");
    };
    let Some(crate::ast::linear::OperandInput {
        source:
            crate::ast::linear::OperandSource::Result {
                value: crate::ast::linear::ExprResult::Variable { id: value, .. },
                ..
            },
        ..
    }) = &ret.value
    else {
        panic!("variable expected");
    };
    assert_eq!(*value, crate::ast::linear::VariableId::from(local.as_ref()));
}

#[test]
fn recursive_generic_unit_uses_holder_without_recursing_forever() {
    let ast = valid(
        "unit Node<T> { pub next:$Node<T>; pub value:T; }; func<T> inspect(a:$Node<T>) -> $Node<T> { return a; } func build(next:$Node<i32>) { var node = Node<i32>{next,1}; var result = inspect<i32>(@node); }",
    );
    let concrete = ast
        .symbols
        .types
        .get_by_name(&ast.config.symbol_name("Node<i32>"))
        .unwrap();
    let CompileType::Unit(unit) = ast.symbols.types.get(concrete) else {
        panic!("unit expected");
    };
    let CompileType::Ref(reference) = ast.symbols.types.get(unit.members[0].member_type) else {
        panic!("reference expected");
    };
    assert_eq!(reference.base, concrete);
}
