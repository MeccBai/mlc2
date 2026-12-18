use crate::ast::{Config, FuncIndex, TypeIndex, linear::ConstantData, symbols::Resolution};
use crate::parser::out::Span;
use std::{
    cell::Cell,
    marker::PhantomData,
    sync::{Arc, MutexGuard},
};

mod arithmetic;
mod instance;
pub mod scalar;
pub use arithmetic::{checked_integer, float_operation};
pub use instance::CtfeInstance;
mod value;
pub(crate) use value::{ConstantValue, check_arithmetic, check_integer_range, reject_zero_divisor};

/// A checked call selected for compile-time execution.
pub struct CtfeCall<'a> {
    pub function: FuncIndex,
    pub name: &'a str,
    pub result_type: TypeIndex,
    pub arguments: &'a [ConstantData],
    pub span: Span,
}

pub trait Executor: Send + Sync {
    fn ctfe_call(
        &self,
        call: CtfeCall<'_>,
        symbols: &dyn Resolution,
        config: &mut Config,
    ) -> Result<Option<ConstantData>, String>;
}
thread_local! { static EXECUTOR: Cell<Option<Arc<dyn Executor>>> = const {Cell::new(None)}; }
// A TLS installation must be restored on its originating thread.
pub struct Guard(
    Option<Arc<dyn Executor>>,
    PhantomData<MutexGuard<'static, ()>>,
);
pub fn install(executor: Arc<dyn Executor>) -> Guard {
    install_optional(Some(executor))
}
pub(crate) fn install_optional(executor: Option<Arc<dyn Executor>>) -> Guard {
    Guard(EXECUTOR.replace(executor), PhantomData)
}
impl Drop for Guard {
    fn drop(&mut self) {
        EXECUTOR.with(|slot| {
            slot.replace(self.0.take());
        });
    }
}
pub fn executor() -> Option<Arc<dyn Executor>> {
    EXECUTOR.with(|slot| {
        let current = slot.take();
        slot.set(current.clone());
        current
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Stub;
    impl Executor for Stub {
        fn ctfe_call(
            &self,
            _: CtfeCall<'_>,
            _: &dyn Resolution,
            _: &mut Config,
        ) -> Result<Option<ConstantData>, String> {
            unreachable!()
        }
    }

    #[test]
    fn workers_restore_their_own_executor_after_nested_install() {
        let shared: Arc<dyn Executor> = Arc::new(Stub);
        let _guard = install(shared.clone());
        std::thread::scope(|scope| {
            for _ in 0..2 {
                let captured = executor().unwrap();
                scope.spawn(move || {
                    assert!(executor().is_none());
                    {
                        let _worker = install(captured.clone());
                        {
                            let _nested = install(Arc::new(Stub));
                            assert!(!Arc::ptr_eq(&executor().unwrap(), &captured));
                        }
                        assert!(Arc::ptr_eq(&executor().unwrap(), &captured));
                    }
                    assert!(executor().is_none());
                });
            }
        });
        assert!(Arc::ptr_eq(&executor().unwrap(), &shared));
    }
}
