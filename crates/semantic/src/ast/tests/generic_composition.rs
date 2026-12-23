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
         pub Cell<T>::func get(self)->T {return self.value;}
         generic Readable(T)=interface T {using Item; func get(self)->Item;};
         func<I:Readable> read(c:I)->I::Item { return c.get(); }
         func<I:std::meta::Types> project(row:Tuple<I::Item>)->Tuple<I::Item>{return row;}
         func main()->i32 {
             val x:i32=read(Cell<i32>{42});
             val row=project<Cell<i32>,Cell<bool>>(Tuple<i32,bool>{x,true});
             return row._0;
         }",
    );
}

#[test]
fn callable_projections_resolve_actual_operator_and_function_signatures() {
    valid(
        "import std::meta;
         unit Offset { pub n:i32; }
         #[operator(Call)]#
         pub Offset::func add($self,x:i32)->i32{return self->n+x;}
         generic Callable(F,R,A:std::meta::Types)=interface F {
             #[operator(Call)]# func invoke($self,args:A)->R;
         };
         func<F:Callable<i32,i32>> invoke(f:F,x:i32)->std::meta::return_of<F>{return f(x);}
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
