use crate::ast::{Config, FuncIndex, TypeIndex, linear::ConstantData, symbols::Resolution};
use crate::parser::out::Span;
use std::{cell::RefCell, rc::Rc};

mod arithmetic;
pub mod scalar;
mod source;
pub use arithmetic::{checked_integer, float_operation};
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

impl CtfeCall<'_> {
    pub fn worker_source(&self, symbols: &dyn Resolution) -> Result<String, String> {
        let arguments = self
            .arguments
            .iter()
            .map(|argument| source::data_source(argument, symbols))
            .collect::<Result<Vec<_>, _>>()?
            .join(",");
        let returns = source::type_source(self.result_type, symbols);
        let symbol = symbols.get_function_regular(self.function);
        let callee = if let Some((name, types, values)) = &symbol.const_instance {
            let mut args = types
                .iter()
                .map(|ty| source::type_source(*ty, symbols))
                .collect::<Vec<_>>();
            for value in values {
                args.push(format!("({})", source::data_source(value, symbols)?));
            }
            format!("{name}<{}>", args.join(","))
        } else {
            source::syntax_name(self.name)
        };
        Ok(format!(
            "func __mlc_ctfe_value()->{returns} {{return {callee}({arguments});}}"
        ))
    }
}

pub trait Executor {
    fn ctfe_call(
        &self,
        call: CtfeCall<'_>,
        symbols: &dyn Resolution,
        config: &mut Config,
    ) -> Result<Option<ConstantData>, String>;
}
thread_local! { static EXECUTOR: RefCell<Option<Rc<dyn Executor>>> = RefCell::new(None); }
pub struct Guard(Option<Rc<dyn Executor>>);
pub fn install(executor: Rc<dyn Executor>) -> Guard {
    Guard(EXECUTOR.replace(Some(executor)))
}
impl Drop for Guard {
    fn drop(&mut self) {
        EXECUTOR.with(|slot| {
            slot.replace(self.0.take());
        });
    }
}
pub(crate) fn executor() -> Option<Rc<dyn Executor>> {
    EXECUTOR.with(|slot| slot.borrow().clone())
}
