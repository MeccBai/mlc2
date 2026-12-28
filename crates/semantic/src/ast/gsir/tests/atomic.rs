use super::*;
use crate::diagnostic::error::{CompileError, IllegalUseError};

fn probe(body: &str) -> AnalyzedAst {
    let ast = analyze(&format!(
        "import std::atomic::intrinsics;
         using _ = {{std::atomic::intrinsics::Order, std::atomic::intrinsics::load,
             std::atomic::intrinsics::store, std::atomic::intrinsics::compare_exchange}};
         #[atomic]# export unit<T> Cell {{ value:T; }};
         impl Cell<T> {{ api func<const order:Order> probe($self, value:T) {{ {body} }} }}"
    ));
    assert!(ast.symbols.instances.interfaces.is_empty());
    ast
}

#[test]
fn atomic_orders_and_receivers_are_checked_before_storage_is_concrete() {
    use IllegalUseError::*;
    for (body, expected) in [
        ("load(self);", ArgumentCountMismatch),
        ("load(self, true);", AtomicOrderConstant),
        ("load(self, Order::Release);", InvalidAtomicOrder),
        ("store(self, value, Order::Acquire);", InvalidAtomicOrder),
        (
            "compare_exchange(self, value, load(self, order), order, Order::Release);",
            InvalidFailureOrder,
        ),
        (
            "compare_exchange(self, value, load(self, order), Order::Release, Order::Acquire);",
            InvalidFailureOrder,
        ),
        (
            "load(0, order);",
            InvalidBuiltinArgument {
                name: "std::atomic::intrinsics::load".into(),
            },
        ),
    ] {
        let ast = probe(body);
        assert_eq!(
            ast.config.error_handle().first_error(),
            Some(CompileError::IllegalUse(expected)),
            "{body}: {:?}",
            ast.config.error_handle()
        );
    }
}

#[test]
fn symbolic_storage_propagates_through_atomic_calls() {
    for body in [
        "load(self, order);",
        "store(self, load(self, Order::Acquire), Order::Release);",
        "compare_exchange(self, value, load(self, order), Order::AcqRel, Order::Acquire);",
    ] {
        let ast = probe(body);
        assert!(
            ast.config.error_handle().is_empty(),
            "{body}: {:?}",
            ast.config.error_handle()
        );
    }
    let ast = probe("load(self, order).missing();");
    let errors = ast.config.error_handle();
    assert!(
        matches!(errors.first_error(), Some(CompileError::IllegalUse(IllegalUseError::Capability { reason })) if reason.contains("missing")),
        "{errors:?}"
    );
}

#[test]
fn known_atomic_storage_is_checked_even_in_an_unused_template() {
    for (ty, expected) in [
        ("i32", None),
        ("bool", Some(IllegalUseError::InvalidAtomic)),
    ] {
        let ast = analyze(&format!(
            "import std::atomic::intrinsics;
             #[atomic]# unit Cell {{ word:{ty}; }};
             func<T> probe(cell:$Cell) {{
                 std::atomic::intrinsics::load(cell, std::atomic::intrinsics::Order::Acquire);
             }}"
        ));
        assert_eq!(
            ast.config.error_handle().first_error(),
            expected.map(CompileError::IllegalUse),
            "{ty}: {:?}",
            ast.config.error_handle()
        );
    }
}
