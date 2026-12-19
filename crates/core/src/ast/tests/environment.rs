use super::*;
use crate::diagnostic::error::IllegalUseError;

#[test]
fn environment_supplies_complete_tail_or_uses_explicit_arguments() {
    valid(
        "func read(first:i32, env key:i32, env offset:i32)->i32 { return first+key+offset; } func main(){ anonymous env(key=2,offset=3) { read(1); read(1,4,5); if(true){read(1);} } }",
    );
}

#[test]
fn environment_can_supply_declared_parameters_to_inner_calls() {
    valid(
        "func inner(env key:i32)->i32{return key;} func outer(env key:i32)->i32{return inner();} func main(){anonymous env(key=2){outer();}}",
    );
}

#[test]
fn environment_types_participate_in_inference() {
    valid(
        "func<T> read(env key:T)->T { return key; } func main(){ anonymous env(key=2) { var value:i32=read(); } }",
    );
}

#[test]
fn explicit_environment_overrides_a_binding_with_an_incompatible_type() {
    valid("func read(env key:i32){} func main(){ anonymous env(key=true) { read(1); } }");
    let ast = invalid_semantics(
        "func read(env key:i32){} func main(){ anonymous env(key=true) { read(); } }",
    );
    assert!(matches!(ast.config.error_handle().first_error(),
        Some(CompileError::IllegalUse(IllegalUseError::EnvironmentTypeMismatch { name, .. })) if name == "key"));
}

#[test]
fn environment_applies_to_both_associated_and_member_calls() {
    valid(
        "unit Counter{}; pub Counter::func read($self, env key:i32)->i32{return key;} Counter::func static_read(env key:i32)->i32{return key;} func main(){var p=Counter{};anonymous env(key=2){p.read(); Counter::read(@p); Counter::static_read();}}",
    );
}

#[test]
fn partial_environment_and_nested_environment_are_rejected() {
    assert_error(
        "func read(env key:i32,env value:i32){} func main(){anonymous env(key=2,value=3){read(1);}}",
        "read(1)",
        CompileError::IllegalUse(IllegalUseError::EnvironmentArguments),
    );
    assert_error(
        "func main(){anonymous env(key=1){if(true){anonymous env(key=2){}}}}",
        "anonymous env(key=2){}",
        CompileError::IllegalUse(IllegalUseError::NestedEnvironment),
    );
}

#[test]
fn environment_lookup_stops_at_function_boundary() {
    assert_error(
        "func inner(env key:i32){} func outer(){inner();} func main(){anonymous env(key=1){outer();}}",
        "inner()",
        CompileError::IllegalUse(IllegalUseError::MissingEnvironment { name: "key".into() }),
    );
}

#[test]
fn owned_resources_cannot_be_environment_parameters() {
    assert_error(
        "unit Wrapper{pub value:res $mut i32;};func use_env(env value:Wrapper){}",
        "use_env",
        CompileError::IllegalUse(IllegalUseError::EnvironmentOwnsResource),
    );
}
