//! Binds the independent evaluator to the current compiler's type and symbol indices.
use crate::ast::symbols::SymbolLookup;
use crate::ast::{
    Config, FuncIndex, TypeIndex,
    linear::{CompilerModel, ConstantData},
    operand::ConstValue,
    symbols::Resolution,
    types::{BaseType, CompileType, base_type::DataType},
};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::Span;
use std::sync::Arc;
mod instance;
pub use instance::CtfeInstance;
pub use mlc_eval::{Executor, checked_integer, float_operation, scalar};
pub(crate) use mlc_eval::{check_arithmetic, reject_zero_divisor};
pub(crate) type ConstantValue = mlc_eval::ConstantValue<CompilerModel>;
pub type CtfeCall<'a> = mlc_eval::CtfeCall<'a, CompilerModel>;
pub type Guard = mlc_eval::Guard<CompilerModel>;

thread_local! {static EXECUTOR:mlc_eval::ExecutorSlot<CompilerModel>=const {std::cell::Cell::new(None)};}
impl mlc_eval::Host for CompilerModel {
    type Symbols<'a> = dyn SymbolLookup + 'a;
    type Config = Config;
    type Instance = CtfeInstance;
    fn literal_type(value: &ConstValue) -> TypeIndex {
        value.ty
    }
    fn scalar(ty: TypeIndex, value: String) -> ConstValue {
        ConstValue { ty, value }
    }
    fn boolean(symbols: &dyn SymbolLookup) -> TypeIndex {
        symbols.get_base(DataType::Boolean, 1, false)
    }
    fn base<'a>(symbols: &'a dyn SymbolLookup, ty: TypeIndex) -> Option<&'a BaseType> {
        if ty.is_empty() {
            return None;
        }
        match symbols.get_type(ty).unqualified(symbols) {
            CompileType::Base(base) => Some(base),
            _ => None,
        }
    }
    fn array_len(symbols: &dyn SymbolLookup, ty: TypeIndex) -> Option<usize> {
        match symbols.get_type(ty).unqualified(symbols) {
            CompileType::List(array) => Some(array.length),
            _ => None,
        }
    }
    fn normalize(
        value: &ConstValue,
        target: TypeIndex,
        symbols: &dyn SymbolLookup,
    ) -> Option<ConstValue> {
        crate::infer::numeric::normalize_scalar(value, target, symbols)
    }
    fn resolve<'a>(
        symbols: &'a dyn SymbolLookup,
        function: FuncIndex,
    ) -> Option<mlc_eval::Function<'a, Self>> {
        let symbol = symbols.get_function_regular(function);
        Some(mlc_eval::Function {
            name: &symbol.name,
            result_type: symbol.ret_type?,
            uses_c_abi: symbol
                .attributes
                .iter()
                .any(crate::ast::attribute::FuncAttribute::uses_c_abi),
        })
    }
    fn instance(
        symbols: &dyn SymbolLookup,
        function: FuncIndex,
    ) -> Result<Option<CtfeInstance>, String> {
        instance::instance(symbols, function)
    }
    fn executor_slot() -> &'static std::thread::LocalKey<mlc_eval::ExecutorSlot<Self>> {
        &EXECUTOR
    }
}
pub fn install(executor: Arc<dyn Executor<CompilerModel>>) -> Guard {
    install_optional(Some(executor))
}
pub fn install_optional(executor: Option<Arc<dyn Executor<CompilerModel>>>) -> Guard {
    mlc_eval::install(executor)
}
pub fn executor() -> Option<Arc<dyn Executor<CompilerModel>>> {
    mlc_eval::executor::<CompilerModel>()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Stub;
    impl Executor<CompilerModel> for Stub {
        fn ctfe_call(
            &self,
            _: CtfeCall<'_>,
            _: &dyn SymbolLookup,
            _: &mut Config,
        ) -> Result<Option<ConstantData>, String> {
            unreachable!()
        }
    }

    #[test]
    fn workers_restore_their_own_executor_after_nested_install() {
        let shared: Arc<dyn Executor<CompilerModel>> = Arc::new(Stub);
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

pub(crate) fn check_integer_range(
    value: i128,
    target: TypeIndex,
    config: &mut Config,
    symbols: &dyn SymbolLookup,
    span: Span,
) -> bool {
    if let Err(error) = crate::infer::numeric::integer_range(value, target, symbols) {
        config.submit_error(CompileError::IllegalUse(error), span);
        return false;
    }
    true
}
