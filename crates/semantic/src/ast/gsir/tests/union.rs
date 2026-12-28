//! No template in these probes is instantiated. The declaration must prove
//! membership for every allowed substitution, not just one possible binding.
use super::analyze;
use crate::diagnostic::error::{CompileError, IllegalUseError};

fn check(declaration: &str, valid: bool) {
    let source = format!("unit End {{}}; union Step<T> = T ? End; {declaration}");
    let ast = analyze(&source);
    assert!(ast.symbols.instances.functions.is_empty(), "{source}");
    assert!(ast.symbols.instances.interfaces.is_empty(), "{source}");
    let errors = ast.config.error_handle();
    assert_eq!(
        errors.errors.len(),
        usize::from(!valid),
        "{source}\n{errors:?}"
    );
    if !valid {
        let mismatch = match errors.first_error() {
            Some(CompileError::IllegalUse(IllegalUseError::Capability { reason })) => {
                reason.contains("Expected") || reason.contains("union candidate")
            }
            Some(CompileError::IllegalUse(IllegalUseError::TypeMismatched { .. })) => true,
            _ => false,
        };
        assert!(mismatch, "{source}\n{errors:?}");
    }
}

#[test]
fn symbolic_union_checks_returns_field_assignments_and_interface_results() {
    for (source, original, mutation) in [
        (
            "func<T> find(input:Step<T>)->Step<T> {val item = input?; return VALUE;}",
            "item",
            "true",
        ),
        (
            "unit Cursor<J> {inner:Step<J>;}
             impl Cursor<J> { pub func advance($mut self, item:J) {self->inner = VALUE;} }",
            "item",
            "false",
        ),
        (
            "generic Front(I,T) = interface I {
                 func pop_front($mut self)->Step<T>;
                 func is_empty($self)->bool;
             };
             func<I:Front<T>,T> drain(var source:I)->Step<T> {return source.VALUE();}",
            "pop_front",
            "is_empty",
        ),
    ] {
        check(&source.replace("VALUE", original), true);
        check(&source.replace("VALUE", mutation), false);
    }
}

#[test]
fn membership_accepts_only_guaranteed_equality() {
    for (bound, valid) in [
        ("T == bool", true),
        ("T == i32", false),
        ("T == bool || T == i32", false),
    ] {
        check(
            &format!("generic Bound(T) = {bound}; func<T:Bound> probe()->Step<T> {{return true;}}"),
            valid,
        );
    }
    for (params, valid) in [("T,U", false), ("T:Same<U>,U", true), ("T,U:Same<T>", true)] {
        check(
            &format!(
                "generic Same(A,B) = A == B; func<{params}> probe(x:U)->Step<T> {{return x;}}"
            ),
            valid,
        );
    }
}

#[test]
fn abstract_values_require_proof_even_for_a_concrete_union() {
    // Each branch must select exactly one member. Different branches may
    // select different members, with no implicit widening in either case.
    for (param, members, valid) in [
        ("T", "bool | i32", false),
        ("T:Int", "i32 | End", true),
        ("T:Wide", "i32 | End", false),
        ("T:Either", "i32 | End", false),
        ("T:Either", "bool | i32", true),
        ("T:Either", "i32 | bool", true),
        ("T:Narrow", "bool | i32", false),
    ] {
        for value in ["x", "Choice{x}"] {
            check(
                &format!(
                    "generic Int(X) = X == i32; generic Wide(X) = X == i64;
                     generic Either(X) = X == bool || X == i32;
                     generic Narrow(X) = X == bool || X == i16;
                     union Choice = {members};
                     func<{param}> probe(x:T)->Choice {{return {value};}}"
                ),
                valid,
            );
        }
    }
}

#[test]
fn symbolic_injection_is_exact_and_one_level() {
    for (actual, target, valid) in [
        ("T", "Step<T>", true),
        ("End", "Step<T>", true),
        ("Step<T>", "Step<T>", true),
        ("Step<T>", "Step<Step<T>>", true),
        ("T", "Step<Step<T>>", false),
        ("$T", "Step<$T>", true),
        ("$mut T", "Step<$T>", false),
        ("i32", "Either<T,i64>", false),
        ("i64", "Either<T,i64>", true),
    ] {
        check(
            &format!(
                "union Either<A,B> = A | B; func<T> probe(x:{actual})->{target} {{return x;}}"
            ),
            valid,
        );
    }
}

#[test]
fn nested_candidates_use_the_declared_argument_order() {
    for (actual, valid) in [("Failure<E>", true), ("Failure<T>", false), ("T", true)] {
        check(
            &format!(
                "unit Failure<X> {{pub error:X;}} union Result<A,B> = A ? Failure<B>;
                 func<T,E> probe(x:{actual})->Result<T,E> {{return x;}}"
            ),
            valid,
        );
    }
    check(
        "func<T> probe(x:$T, ok:bool)->Step<$T> {return if ok {x} else {End{}};}",
        true,
    );
}
