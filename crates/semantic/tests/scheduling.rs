use mlc_diagnostic::{error::ErrorHandle, warning::WarningHandle};
use mlc_semantic::ast::{
    AbstractSyntaxTree,
    config::{FileId, GlobalConfig},
    symbols::PackageSymbolTable,
};
fn ast(id: usize, name: &str, source: &str) -> AbstractSyntaxTree {
    let lexed = mlc_semantic::lexer::tokenize(source).unwrap();
    let (module, errors) = mlc_semantic::parser::parse(&lexed.tokens, source.len());
    assert!(errors.is_empty(), "{errors:?}");
    AbstractSyntaxTree::new(
        GlobalConfig::for_file(
            FileId::new(id),
            Vec::new(),
            name.into(),
            name.into(),
            ErrorHandle::new(name.into()),
            WarningHandle::new(name.into()),
        ),
        module.unwrap(),
        Default::default(),
    )
}

#[test]
fn shared_generic_is_emitted_once_in_both_schedules() {
    for threads in [1, 4] {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(|| {
                let mut module = ast(
                    7,
                    "example",
                    "func<T> identity(x:T) -> T { return x; }
 func first() -> i32 { return identity<i32>(1); }
 func second() -> i32 { return identity<i32>(2); }",
                );
                let mut package = PackageSymbolTable::new();
                module.export(&mut package);
                module.analysis(&mut package);
                assert!(!module.config.is_poisoned());
                assert_eq!(module.body.len(), 3);
            });
    }
}

#[test]
fn parallel_function_addresses_distinguish_const_specializations() {
    rayon::ThreadPoolBuilder::new()
        .num_threads(4)
        .build()
        .unwrap()
        .install(|| {
            let mut module = ast(
                7,
                "example",
                "func<const N:i32> pick() -> i32 { return N; }
                 func first() -> i32 { val p = function_get<11>(pick); return function_call(p); }
                 func second() -> i32 { val p = function_get<22>(pick); return function_call(p); }
                 func third() -> i32 { val p = function_get<11>(pick); return function_call(p); }
                 func fourth() -> i32 { val p = function_get<22>(pick); return function_call(p); }",
            );
            let mut package = PackageSymbolTable::new();
            module.export(&mut package);
            module.analysis(&mut package);
            assert!(!module.config.is_poisoned());
            // The two specializations have identical signatures, but distinct keys.
            assert_eq!(module.body.len(), 4 + 2);
        });
}
