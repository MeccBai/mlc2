use super::*;

#[test]
fn capability_result_pattern_infers_a_nested_unit_argument() {
    valid(
        "unit Wrapper<V> {pub value:V;}
         generic Source(I, Element) = interface I {func take($mut self)->Wrapper<Element>;};
         generic Wrapped(S, Data)=Source(S, Data);
         unit MySource {}
         impl MySource {
             pub func take($mut self)->Wrapper<i32> {return Wrapper<i32>{42};}
         }
         func<I:Wrapped<T>,T> use_item(source:I) {}
         func main(){use_item(MySource{});}",
    );
}

#[test]
fn call_operator_and_function_pointer_infer_arguments_and_result() {
    valid(
        "import std::meta;
         generic Invoke(F, Out, Args:std::meta::Types)=interface F {
             #[operator(Call)]# func invoke($self,args:Args)->Out;
         };
         unit Predicate {}
         impl Predicate {
             #[operator(Call)]# pub func test($self,x:i32)->bool {return true;}
         }
         func pred(x:i32)->bool {return false;}
         func<F:Invoke<R,T>,R,T> accept(f:F) {}
         func<F:Invoke<std::meta::return_of<F,T>,T>,T> infer_input(f:F) {}
         func main(){accept(Predicate{});accept(function_get(pred));infer_input(Predicate{});}",
    );
}

#[test]
fn optional_method_and_conflicting_results_cannot_supply_inferred_arguments() {
    for bound in [
        "interface I {func first($self)->V;} || interface I {func second($self)->V;}",
        "interface I {func first($self)->V;func second($self)->V;}",
    ] {
        invalid_semantics(&format!(
            "generic Source(I,V) = {bound};
             unit S {{}}
             impl S {{
                 pub func first($self)->i32 {{return 1;}}
                 pub func second($self)->bool {{return false;}}
             }}
             func<I:Source<T>,T> accept(x:I) {{}}
             func main(){{accept(S{{}});}}"
        ));
    }
}

#[test]
fn expected_types_flow_through_named_fields_and_calls() {
    valid(
        "unit Box<T> { pub value:T; };
         generic Int(T)=T==i32; func<T:Int> make() -> T { return 42; }
         func<T> identity(value:T) -> T { return value; }
         func build() -> Box<Box<i32>> { return Box { Box { make() } }; }
         func main() {
             var x:Box<i32> = Box { make() };
             x = Box { make() };
             var y:[i32:2] = [make(),make()];
             var z:i32 = identity(make());
         }",
    );
}

#[test]
fn inferred_results_are_local_and_do_not_override_explicit_types() {
    for body in [
        "var x = make(); var y:i32 = x;",
        "var x:Box<i32> = Box<bool> { true };",
        "var x:Box<i32> = Box { true };",
    ] {
        invalid_semantics(&format!(
            "unit Box<T> {{ pub value:T; }}; generic Int(T)=T==i32; func<T:Int> make() -> T {{ return 42; }} func main() {{ {body} }}"
        ));
    }
}

#[test]
fn union_context_requires_a_named_constructor_and_unique_template() {
    let declarations = "unit Box<T> {};
        impl Box<T> {
            pub func new() -> Box<T> { return Box<T>{}; }
        }
        union One = Box<i32> | bool;
        union Either = Box<i32> | Box<i64>;";
    valid(&format!(
        "{declarations} func build() -> One {{ return One {{ Box::new() }}; }} func main() {{}}"
    ));
    for (ty, expr) in [
        ("One", "{ Box::new() }"),
        ("Either", "Either { Box::new() }"),
    ] {
        invalid_semantics(&format!(
            "{declarations} func build() -> {ty} {{ return {expr}; }} func main() {{}}"
        ));
    }
}

#[test]
fn infers_associated_swap_and_reuses_explicit_instances() {
    let ast = valid(
        "unit Base {}; impl Base { pub func<T> swap(a:$mut T,b:$mut T) { val temp=$a; $a=$b; $b=temp; } } func main() { var a=10; var b=100; var fa=20.0; var fb=80.0; Base::swap(@mut a,@mut b); Base::swap(@mut fa,@mut fb); Base::swap<i32>(@mut a,@mut b); Base::swap<f64>(@mut fa,@mut fb); }",
    );
    assert_eq!(ast.symbols.instances.interfaces.len(), 2);
}

#[test]
fn associated_inference_preserves_diagnostics() {
    for (declaration, call, message) in [
        (
            "impl Base { pub func<T> same(a:T,b:T) {} }",
            "Base::same(1,true);",
            "Conflicting inferred types",
        ),
        (
            "impl Base { pub func<T> missing() {} }",
            "Base::missing();",
            "Cannot infer generic parameter `T`",
        ),
        (
            "impl Base { pub func<T> f(a:T,b:T) {} }",
            "Base::f(1);",
            "Argument count does not match",
        ),
        (
            "impl Base { pub func<T> f(a:$mut T) {} }",
            "var a=1; Base::f(@a);",
            "Type mismatch",
        ),
        (
            "generic Integer { generic_is_int; }; impl Base { pub func<T:Integer> f(a:T) {} }",
            "Base::f(1.0);",
            "Legacy generic constraints",
        ),
    ] {
        let source = format!("unit Base {{}}; {declaration} func main() {{ {call} }}");
        let ast = invalid_semantics(&source);
        let diagnostic = ast.config.error_handle().render(&source);
        assert!(diagnostic.contains(message), "{diagnostic}");
    }
}

#[test]
fn infers_swap_references_and_reuses_the_explicit_instance() {
    let ast = valid(
        "func<T> swap(a:$mut T,b:$mut T) { var temporary = $a; $a = $b; $b = temporary; } func main() { var a = 1; var b = 2; swap(@mut a,@mut b); swap<i32>(@mut a,@mut b); }",
    );
    assert_eq!(ast.symbols.instances.functions.len(), 1);
}

#[test]
fn infers_multiple_parameters_arrays_units_and_nested_generic_calls() {
    for source in [
        "func<T,U> second(a:T,b:U) -> U { return b; } func main() { var x = second(1,true); }",
        "func<T> first(a:[T:2]) -> T { return a[0]; } func main() { var x = first([1,2]); }",
        "unit Box<T> { pub value:T; }; func<T> read(a:Box<T>) -> T { return a.value; } func main() { var x = read(Box<i32>{1}); }",
        "func<T> inner(a:T) -> T { return a; } func<T> outer(a:T) -> T { return inner(a); } func main() { var x = outer(1); }",
        "func<T> recursive(a:T) -> T { return recursive(a); } func main() { var x = recursive(1); }",
        "func<T> get(a:$T) -> T { return $a; } func main() { var x = 1; var y = get(@mut x); }",
    ] {
        valid(source);
    }
}

#[test]
fn inference_rejects_conflicts_missing_parameters_and_constraints() {
    for (source, message) in [
        (
            "func<T> same(a:T,b:T) {} func main() { same(1,true); }",
            "Conflicting inferred types",
        ),
        (
            "func<T> missing() {} func main() { missing(); }",
            "Cannot infer generic parameter `T`",
        ),
        (
            "generic Integer { generic_is_int; }; func<T:Integer> f(x:T) {} func main() { f(1.0); }",
            "Legacy generic constraints",
        ),
        (
            "func<T> f(a:T,b:T) {} func main() { f(1); }",
            "Argument count does not match",
        ),
        (
            "func<T> f(a:$mut T) {} func main() { var a = 1; f(@a); }",
            "Type mismatch",
        ),
    ] {
        let ast = invalid_semantics(source);
        let diagnostic = ast.config.error_handle().render(source);
        assert!(diagnostic.contains(message), "{diagnostic}");
    }
    invalid_semantics("func<T> f(x:T) {} func main() { var f = 1; f(2); }");
}
