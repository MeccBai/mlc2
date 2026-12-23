//! Constant folding over typed EIR data, plus the execution boundary for CTFE.
use mlc_diagnostic::error::CompileError;
use mlc_eir::{ConstantData, Model};
use mlc_syntax::parser::out::Span;
use mlc_type::BaseType;
use std::{
    cell::Cell,
    marker::PhantomData,
    sync::{Arc, MutexGuard},
    thread::LocalKey,
};
mod arithmetic;
pub use arithmetic::{checked_integer, compare_numeric, float_operation};
pub use mlc_type::scalar;
mod value;
pub use value::{ConstantValue, check_arithmetic, reject_zero_divisor};

pub trait Diagnostics {
    fn is_poisoned(&self) -> bool;
    fn submit_error(&mut self, error: CompileError, span: Span);
}

pub struct Function<'a, M: Host> {
    pub name: &'a str,
    pub result_type: M::TypeIndex,
    pub uses_c_abi: bool,
}

/// Front-end operations needed for typed folding. The evaluator has no symbol table of its own.
pub trait Host: Model {
    type Symbols<'a>: ?Sized;
    type Config: Diagnostics;
    type Instance;
    fn literal_type(value: &Self::ConstValue) -> Self::TypeIndex;
    fn scalar(ty: Self::TypeIndex, value: String) -> Self::ConstValue;
    fn boolean(symbols: &Self::Symbols<'_>) -> Self::TypeIndex;
    fn base<'a>(symbols: &'a Self::Symbols<'_>, ty: Self::TypeIndex) -> Option<&'a BaseType>;
    fn array_len(symbols: &Self::Symbols<'_>, ty: Self::TypeIndex) -> Option<usize>;
    fn normalize(
        value: &Self::ConstValue,
        target: Self::TypeIndex,
        symbols: &Self::Symbols<'_>,
    ) -> Option<Self::ConstValue>;
    fn resolve<'a>(
        symbols: &'a Self::Symbols<'_>,
        function: Self::FuncIndex,
    ) -> Option<Function<'a, Self>>;
    fn instance(
        symbols: &Self::Symbols<'_>,
        function: Self::FuncIndex,
    ) -> Result<Option<Self::Instance>, String>;
    fn executor_slot() -> &'static LocalKey<ExecutorSlot<Self>>;
}

pub struct CtfeCall<'a, M: Host> {
    pub function: M::FuncIndex,
    pub name: &'a str,
    pub result_type: M::TypeIndex,
    pub arguments: &'a [ConstantData<M::TypeIndex, M::ConstValue>],
    pub span: Span,
}
impl<M: Host> CtfeCall<'_, M> {
    pub fn instance(&self, symbols: &M::Symbols<'_>) -> Result<Option<M::Instance>, String> {
        M::instance(symbols, self.function)
    }
}

pub trait Executor<M: Host>: Send + Sync {
    fn ctfe_call(
        &self,
        call: CtfeCall<'_, M>,
        symbols: &M::Symbols<'_>,
        config: &mut M::Config,
    ) -> Result<Option<ConstantData<M::TypeIndex, M::ConstValue>>, String>;
}

pub type ExecutorSlot<M> = Cell<Option<Arc<dyn Executor<M>>>>;
/// Restoring a TLS value must happen on its originating thread.
pub struct Guard<M: Host>(
    Option<Arc<dyn Executor<M>>>,
    PhantomData<MutexGuard<'static, ()>>,
);
pub fn install<M: Host>(executor: Option<Arc<dyn Executor<M>>>) -> Guard<M> {
    Guard(M::executor_slot().replace(executor), PhantomData)
}
impl<M: Host> Drop for Guard<M> {
    fn drop(&mut self) {
        M::executor_slot().replace(self.0.take());
    }
}
pub fn executor<M: Host>() -> Option<Arc<dyn Executor<M>>> {
    M::executor_slot().with(|slot| {
        let current = slot.take();
        slot.set(current.clone());
        current
    })
}
