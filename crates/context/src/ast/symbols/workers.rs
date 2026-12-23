//! Report failed claims and order completed callables for deterministic emission.
use super::{InstanceProvider, PackageSymbolTable};
use crate::ast::{config::Config, function::instantiate::InstanceKey};
pub type Workers = mlc_instance::InstanceWorkers;
pub type Request = mlc_instance::InstanceRequest;
pub fn claim(symbols: &dyn InstanceProvider, key: &InstanceKey, config: &mut Config) -> Request {
    let request = symbols.request_instance(key);
    if matches!(request, Request::Failed) {
        config.propagate_poison();
    }
    request
}
use crate::ast::linear::{Callable, CompilerModel};
impl mlc_symbols::target::InstanceOrder<CompilerModel> for Callable {
    fn sort_key(&self, batch: &PackageSymbolTable) -> (usize, String) {
        let name = match self {
            Callable::Function(id) => &batch.get_function(*id, false).name,
            Callable::Interface(id) => &batch.get_interface(*id, false).name,
        };
        (self.file().index(), name.clone())
    }
}
