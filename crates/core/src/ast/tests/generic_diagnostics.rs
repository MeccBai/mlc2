use super::*;
use crate::diagnostic::error::IllegalUseError;

#[test]
fn generic_body_is_parsed_immediately_but_names_wait_for_instantiation() {
    invalid_syntax("export func<T> deferred(x:T)->T { return + ; }");
    let definition = "export func<T> deferred(x:T)->T { return missing; }";
    let ast = valid(definition);
    assert!(ast.symbols.instances.functions.is_empty());
    let ast = invalid_semantics(&format!("{definition} func main() {{ deferred<i32>(1); }}"));
    assert_eq!(
        ast.config.error_handle().first_error(),
        Some(CompileError::Resolve(
            crate::diagnostic::error::ResolveError::UnknownVariable
        ))
    );
}

#[test]
fn unknown_bounds_fail_at_declaration_for_functions_units_and_methods() {
    for source in [
        "func<T:Missing> f(x:T) {}",
        "unit Box<T:Missing> { value:T; }",
        "unit P {} api P::func<T:Missing> f(x:T) {}",
    ] {
        assert_error(
            source,
            "Missing",
            CompileError::Resolve(crate::diagnostic::error::ResolveError::UnknownConstraint),
        );
    }
}

#[test]
fn generic_unit_and_method_validate_concrete_argument_count() {
    for source in [
        "unit Box<T> {pub value:T;} func main(){val x=Box<i32,bool>{1};}",
        "unit P {} pub P::func<T> f(x:T) {} func main(){P::f<i32,bool>(1);}",
    ] {
        assert_eq!(
            invalid_semantics(source)
                .config
                .error_handle()
                .first_error(),
            Some(CompileError::IllegalUse(
                IllegalUseError::GenericCountMismatch
            )),
            "{source}"
        );
    }
}

#[test]
fn instantiated_call_requires_a_visible_method_with_a_compatible_signature() {
    for method in [
        "",
        "P::func get($self) -> i32 { return 1; }",
        "pub P::func get($self) -> bool { return true; }",
        "pub P::func get($mut self) -> i32 { return 1; }",
        "pub P::func get($self,x:i32) -> i32 { return x; }",
    ] {
        let source = format!(
            "unit P {{}}; {method} func<T> read(x:T)->i32 {{ return x.get(); }} func main() {{ read<P>(P{{}}); }}"
        );
        let ast = invalid_semantics(&source);
        assert!(ast.symbols.instances.functions.is_empty(), "{method}");
    }
}
