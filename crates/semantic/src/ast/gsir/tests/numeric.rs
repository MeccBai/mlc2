use super::*;
use crate::diagnostic::error::{CompileError, IllegalUseError};

fn check(source: &str, valid: bool) {
    let plain = analyze(source);
    let expected = plain.config.error_handle().first_error();
    assert_eq!(expected.is_none(), valid, "{source}: {expected:?}");
    if !valid {
        assert!(
            matches!(
                expected,
                Some(CompileError::IllegalUse(
                    IllegalUseError::IntegerConstantOutOfRange { .. }
                        | IllegalUseError::TypeMismatched { .. }
                        | IllegalUseError::NumericConstantLoss { .. }
                        | IllegalUseError::InvalidBuiltinArgument { .. }
                ))
            ),
            "{source}: {expected:?}"
        );
    }
    let ast = analyze(&source.replace("func probe", "func<T> probe"));
    assert!(ast.symbols.instances.functions.is_empty());
    let errors = ast.config.error_handle();
    // The abstract slots carry declared types, before ELIR adds val bindings.
    let normalize = |mut error: CompileError| {
        if let CompileError::IllegalUse(IllegalUseError::TypeMismatched { found, expected }) =
            &mut error
        {
            *found = found.trim_start_matches("val ").into();
            *expected = expected.trim_start_matches("val ").into();
        }
        error
    };
    assert_eq!(
        errors.first_error().map(normalize),
        expected.map(normalize),
        "{source}: {errors:?}"
    );
    assert_eq!(
        errors.errors.len(),
        usize::from(!valid),
        "{source}: {errors:?}"
    );
}

#[test]
fn constant_initialization_uses_the_value_after_an_explicit_cast() {
    for (ty, expr, valid) in [
        ("u64", "cast<i32>(-1)", false),
        ("u64", "cast<i32>(1)", true),
        ("u64", "cast<u8>(-1)", true),
        ("u8", "255", true),
        ("u8", "256", false),
        ("i8", "-128", true),
        ("i8", "-129", false),
        ("u8", "0xFF", true),
        ("u8", "0x100", false),
        ("u8", "1 + 2", true),
    ] {
        check(&format!("func probe()->{ty} {{return {expr};}}"), valid);
    }
}

#[test]
fn runtime_numbers_check_the_entire_domain() {
    for (source, valid) in [
        (
            "unit Writer {pub index:u64;} func probe(w:$Writer)->u8 {return w->index;}",
            false,
        ),
        ("func probe(x:u64)->u8 {return x;}", false),
        ("func probe(x:i32)->i64 {return x;}", true),
        ("func probe(x:u64)->u8 {return cast<u8>(x);}", true),
        ("func probe(x:f64)->f32 {return x;}", false),
        ("func probe(x:f32)->f64 {return x;}", true),
        ("func probe()->u8 {const n:u64 = 1; return n;}", true),
        ("func probe(x:u64)->u8 {val n = x; return n;}", false),
    ] {
        check(source, valid);
    }
}

#[test]
fn numeric_checks_reach_initializers_and_assignments() {
    for source in [
        "func probe(x:u64) {val y:u8 = x;}",
        "func probe(x:u64) {var y:u8 = 0; y = x;}",
        "func probe(x:u64) {val y:[u8:1] = [x];}",
        "unit Cell {pub n:u8;} func probe(x:u64) {val y = Cell{x};}",
    ] {
        check(source, false);
    }
}

#[test]
fn builtin_targets_distinguish_runtime_arguments_from_constants() {
    for (value, valid) in [("address", false), ("1", true), ("cast<i32>(-1)", false)] {
        check(
            &format!(
                "import std::mem; #[unsafe]# func probe(address:u8) {{std::mem::address<i32>({value});}}"
            ),
            valid,
        );
    }
}
