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
    /// Only generic specializations need a syntax entry. Ordinary arguments
    /// are transferred through the host ABI and never become source text.
    pub fn instance_source(&self, symbols: &dyn Resolution) -> Result<Option<String>, String> {
        let symbol = symbols.get_function_regular(self.function);
        let Some((name, types, values)) = &symbol.const_instance else {
            return Ok(None);
        };
        let render = |ty| source::type_in(ty, symbols, Some(self.function.file_id()));
        let params = symbol
            .params
            .iter()
            .enumerate()
            .map(|(i, (ty, _))| format!("a{i}:{}", render(*ty)))
            .collect::<Vec<_>>()
            .join(",");
        let arguments = (0..symbol.params.len())
            .map(|i| format!("a{i}"))
            .collect::<Vec<_>>()
            .join(",");
        let returns = render(self.result_type);
        let mut args = types.iter().map(|ty| render(*ty)).collect::<Vec<_>>();
        for value in values {
            args.push(format!("({})", source::data_source(value, symbols)?));
        }
        let callee = format!("{name}<{}>", args.join(","));
        Ok(Some(format!(
            "func __mlc_ctfe_value({params})->{returns} {{return {callee}({arguments});}}"
        )))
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
