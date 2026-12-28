use super::*;
use crate::diagnostic::error::ResolveError;

#[test]
fn legacy_constraints_are_rejected_before_instantiation() {
    for declaration in [
        "generic Number { generic_is_int; }",
        "generic Reader { pub func read($self)->i32; }",
        "generic Combined = Reader && Writer;",
        "generic SelfReference = SelfReference;",
        "generic Associated { using Item; }",
    ] {
        assert_error(
            declaration,
            declaration.split_whitespace().nth(1).unwrap(),
            CompileError::Resolve(ResolveError::LegacyConstraint),
        );
    }
}

#[test]
fn associated_types_project_through_constrained_parameters_and_packs() {
    valid(
        "import std::meta;
         using _ = std::meta::Tuple;
         unit Cell<T> { pub using Item=T; pub value:T; }
         impl Cell<T> {
             pub func get(self)->T {return self.value;}
         }
         generic Readable(T)=interface T {using Item; func get(self)->Item;};
         func<I:Readable> read(c:I)->I::Item { return c.get(); }
         generic Readers(P:std::meta::Types)=all(P,Readable);
         func<I:Readers> project(row:Tuple<I::Item>)->Tuple<I::Item>{return row;}
         func main()->i32 {
             val x:i32=read(Cell<i32>{42});
             val row=project<Cell<i32>,Cell<bool>>(Tuple<i32,bool>{x,true});
             return row._0;
         }",
    );
}

#[test]
fn pack_capabilities_check_each_concrete_element_and_allow_empty_sequences() {
    let declarations = "import std::meta;
        generic Source(I) = interface I { using R = I::Item; };
        generic Sources(I:std::meta::Types) = all(I, Source);
        unit A { pub using Item=i32; }
        unit B { using Item=i32; }
        func<T,P:Sources> check_pack() {}";
    valid(&format!(
        "{declarations} func main(){{check_pack<i32,A,A>();check_pack<i32>();}}"
    ));
    for types in ["A,B", "A,i32", "B,A"] {
        let ast = invalid_semantics(&format!(
            "{declarations} func main(){{check_pack<i32,{types}>();}}"
        ));
        let index = usize::from(types.starts_with('A'));
        let errors = format!("{:?}", ast.config.error_handle().errors);
        assert!(errors.contains(&format!("element {index}")), "{errors}");
    }
}

#[test]
fn callable_projections_resolve_actual_operator_and_function_signatures() {
    valid(
        "import std::meta;
         unit Offset { pub n:i32; }
         impl Offset {
             #[operator(Call)]#
             pub func add($self,x:i32)->i32{return self->n+x;}
         }
         generic Callable(F,R,A:std::meta::Types)=interface F {
             #[operator(Call)]# func invoke($self,args:A)->R;
         };
         func<F:Callable<i32,i32>> invoke(f:F,x:i32)->std::meta::return_of<F,i32>{return f(x);}
         func identity(x:i32)->i32{return x;}
         func main()->i32{
             val a=invoke(Offset{1},41);
             return invoke(function_get(identity),a);
         }",
    );
}

#[test]
fn applied_bounds_do_not_turn_into_unconstrained_parameters() {
    let ast = invalid_semantics("func<T:Missing<i32>> take(value:T) {}");
    assert_eq!(
        ast.config.error_handle().first_error(),
        Some(CompileError::Resolve(ResolveError::UnknownConstraint))
    );
}
