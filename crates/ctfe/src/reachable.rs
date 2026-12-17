use super::*;
use mlc_core::ast::{
    Function,
    arena::FuncIndex,
    attribute::FuncAttribute,
    builtins::Builtin,
    linear::{Callable, Callee, ExprInst, Intrinsic},
};
use std::collections::HashSet;

pub(super) fn collect(
    entry: FuncIndex,
    asts: Vec<AbstractSyntaxTree>,
    package: &PackageSymbolTable,
) -> Result<Vec<Function>, String> {
    let mut bodies: HashMap<_, _> = asts
        .into_iter()
        .flat_map(|ast| ast.body)
        .map(|function| (Callable::of(&function), function))
        .collect();
    let mut pending = vec![(Callable::Function(entry), Vec::new())];
    let mut visited = HashSet::new();
    let mut reachable = Vec::new();
    while let Some((callable, mut chain)) = pending.pop() {
        if !visited.insert(callable) {
            continue;
        }
        let (name, attributes, builtin) = match callable {
            Callable::Function(index) => {
                let symbol = package.get_function(index, false);
                (&symbol.name, &symbol.attributes, symbol.builtin())
            }
            Callable::Interface(index) => {
                let symbol = package.get_interface(index, false);
                (&symbol.name, &symbol.attributes, None)
            }
        };
        chain.push(name.clone());
        let reject = |reason| format!("{reason}: {}", chain.join(" -> "));
        if attributes.iter().any(FuncAttribute::uses_c_abi) {
            return Err(reject("const functions cannot call C functions"));
        }
        if let Some(builtin) = builtin {
            if builtin == Builtin::Address {
                return Err(reject("CTFE cannot construct arbitrary addresses"));
            }
            continue;
        }
        let function = bodies
            .remove(&callable)
            .or_else(|| callable.instance(package.file(callable.file()).unwrap()))
            .ok_or_else(|| reject("CTFE requires a function body"))?;
        let eir = function.eir().map_err(|error| error.to_string())?;
        if eir.mutable_global_span().is_some() {
            return Err(reject("CTFE cannot access global val bindings"));
        }
        for instruction in eir.instruction_stream() {
            match instruction {
                ExprInst::Call { callee, .. } => {
                    if matches!(callee, Callee::Indirect { .. }) {
                        return Err(reject("CTFE cannot make indirect calls"));
                    }
                    if let Some(target) = Callable::from_call(callee) {
                        pending.push((target, chain.clone()));
                    }
                }
                ExprInst::Intrinsic {
                    op: Intrinsic::Atomic { .. },
                    ..
                } => return Err(reject("CTFE cannot access atomic storage")),
                ExprInst::Intrinsic {
                    op: Intrinsic::Create { .. } | Intrinsic::Address { .. },
                    ..
                } => {
                    return Err(reject("CTFE cannot construct arbitrary addresses"));
                }
                _ => {}
            }
        }
        reachable.push(function);
    }
    Ok(reachable)
}
