//! No caller is permitted in these probes. Diagnostics must come from the definition.
use super::*;
use crate::diagnostic::error::{CompileError, IllegalUseError, ResolveError};

#[test]
fn resource_binding_preserves_the_declared_policy_after_builtin_inference() {
    check(
        "import std::mem;
         unit<T> Block {pub value:T;}
         func<B> dispose(block:$mut B) {}
         resource<B> Policy: $mut B {null = null; deconstruct = dispose<B>(self);}
         unit<T> Storage {pub ptr:$mut Block<T>; pub lock:res<Policy,$mut Block<T>>;}
         func<T> initialize(block:$mut Block<T>)->$mut Block<T> {return block;}
         #[unsafe]# func<T> probe(value:T) {
             var ptr = std::mem::unsafe_create(Block{value});
             var lock:res<Policy,$mut Block<T>> = initialize(ptr);
             var storage = Storage{ptr,lock};
         }",
        None,
    );
}

fn check(source: &str, expected: Option<CompileError>) {
    let ast = analyze(source);
    assert!(ast.symbols.instances.functions.is_empty(), "{source}");
    let diagnostics = ast.config.error_handle();
    assert_eq!(
        diagnostics.first_error(),
        expected,
        "{source}\n{diagnostics:?}"
    );
    assert_eq!(
        diagnostics.errors.len(),
        usize::from(expected.is_some()),
        "{source}\n{diagnostics:?}"
    );
}

#[test]
fn ordinary_and_template_calls_share_builtin_diagnostics() {
    for (imports, expression) in [
        ("", "str::len(true)"),
        ("", "str::len()"),
        ("", "str::len<i32>(\"a\")"),
        ("", "cast<i32>(\"a\")"),
        ("", "size<i32,bool>()"),
        ("import std::mem;", "std::mem::unsafe_create(5, 1)"),
        ("import std::mem;", "std::mem::null_alloc<i32>(false)"),
        (
            "import std::bit;",
            "std::bit::and(cast<u8>(1),cast<u16>(1))",
        ),
        ("import std::bit;", "std::bit::shl(1)"),
        ("import std::bit;", "std::bit::not<i32>(1)"),
    ] {
        let source = format!("{imports} #[unsafe]# func probe() {{ {expression}; }}");
        let plain = analyze(&source);
        let error = plain.config.error_handle().first_error();
        assert!(
            matches!(
                error,
                Some(CompileError::IllegalUse(
                    IllegalUseError::InvalidBuiltinArgument { .. }
                        | IllegalUseError::ArgumentCountMismatch
                        | IllegalUseError::GenericCountMismatch
                ))
            ),
            "{source}\n{error:?}"
        );
        check(&source.replace("func probe", "func<T> probe"), error);
    }
}

#[test]
fn builtin_result_types_reach_following_method_calls() {
    for source in [
        "func<T> probe() {val n = str::len(\"a\"); n.absent();}",
        "export const func<const N:u64> probe(s:str)->u64 {val n = str::len(s); n.absent(); return n;}",
        "import std::mem; import std::meta;
         unit<T> List : std::meta::Unsafe {items:res $mut T;}
         impl List<T> { func new()->List<T> {
             var items:res = std::mem::null_alloc<T>(1);
             items.absent();
             return List{items};
         } }",
        "import std::builtin; func<T> probe() {std::builtin::is_debug().absent();}",
        "import std::bit; func<T> probe() {std::bit::not(1).absent();}",
    ] {
        check(
            source,
            Some(CompileError::Resolve(ResolveError::UnknownInterface)),
        );
    }
}

#[test]
fn unsafe_permission_follows_the_declaring_function_and_method() {
    for (prefix, declaration, end) in [("", "func<T> probe(x:T)", ""), ("impl Box<T> {", "func new(x:T)", "}")] {
        for (attr, allowed) in [("", false), ("#[unsafe]#", true)] {
            let source = format!(
                "import std::mem; unit<T> Box {{pub value:T;}}
                 {prefix}{attr} {declaration} {{val p = std::mem::unsafe_create(Box{{x}});}}{end}"
            );
            check(
                &source,
                (!allowed).then(|| {
                    CompileError::IllegalUse(IllegalUseError::UnsafeRequired {
                        operation: "std::mem::unsafe_create".into(),
                    })
                }),
            );
        }
    }
}

#[test]
fn builtin_identity_comes_from_the_visible_symbol() {
    check(
        "func<T> probe() {std::mem::unsafe_create(1);}",
        Some(CompileError::Resolve(ResolveError::UnknownFunction)),
    );
    check(
        "import std::mem; using create = std::mem::unsafe_create;
         func<T> probe() {create(1);}",
        Some(CompileError::IllegalUse(IllegalUseError::UnsafeRequired {
            operation: "std::mem::unsafe_create".into(),
        })),
    );
    check(
        "import std::mem; func unsafe_create(x:bool)->bool {return x;}
         func<T> probe()->bool {return unsafe_create(true);}",
        None,
    );
    check(
        "func<T> probe(cast:func(bool)->bool)->bool {return cast(true);}",
        None,
    );
}

#[test]
fn valid_symbolic_builtins_do_not_require_concrete_layouts() {
    check(
        "import std::mem; import std::bit; using alloc = std::mem::null_alloc;
         #[unsafe]# func<T> probe(s:str, n:u64) {
             val width = size<T>();
             var data:res = alloc<T>(n);
             val bits = std::bit::xor(cast<u32>(width), cast<u32>(str::len(s)));
         }",
        None,
    );
}

#[test]
fn symbolic_operands_keep_independent_builtin_facts() {
    for source in [
        "import std::mem; #[unsafe]# func<T> probe(p:T) {
            std::mem::get_addr(p).absent();
        }",
        "import std::mem; #[unsafe]# func<T> probe(x:T) {
            val p = std::mem::unsafe_create(x);
            std::mem::get_addr(p).absent();
        }",
        "import std::bit; func<T> probe(x:T) {std::bit::and(x, 1).absent();}",
    ] {
        check(
            source,
            Some(CompileError::Resolve(ResolveError::UnknownInterface)),
        );
    }
    check(
        "import std::bit; func<T> probe(x:T) {std::bit::and(\"a\", x);}",
        Some(CompileError::IllegalUse(
            IllegalUseError::InvalidBuiltinArgument {
                name: "std::bit::and".into(),
            },
        )),
    );
}
