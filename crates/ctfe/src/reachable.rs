use super::*;
use mlc_core::ast::{
    Function,
    arena::{FuncIndex, InterfaceIndex},
    attribute::FuncAttribute,
    builtins::Builtin,
    linear::{Callee, ExprInst, Intrinsic},
};
use std::collections::HashSet;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Callable {
    Function(FuncIndex),
    Interface(InterfaceIndex),
}

pub(super) fn collect(
    entry: FuncIndex,
    asts: Vec<AbstractSyntaxTree>,
    package: &PackageSymbolTable,
) -> Result<Vec<Function>, String> {
    let key = |function: &Function| match function {
        Function::Func(body) => Callable::Function(body.symbol),
        Function::Interface(body) => Callable::Interface(body.symbol),
    };
    let mut bodies: HashMap<_, _> = asts
        .into_iter()
        .flat_map(|ast| ast.body)
        .map(|function| (key(&function), function))
        .collect();
    for (_, file) in package.arenas().iter() {
        for body in file.function_instances.values() {
            bodies
                .entry(Callable::Function(body.symbol))
                .or_insert_with(|| Function::Func(body.clone()));
        }
        for body in file.interface_instances.values() {
            bodies
                .entry(Callable::Interface(body.symbol))
                .or_insert_with(|| Function::Interface(body.clone()));
        }
    }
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
        if attributes.contains(&FuncAttribute::Cabi) {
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
            .ok_or_else(|| reject("CTFE requires a function body"))?;
        let eir = function.eir().map_err(|error| error.to_string())?;
        if eir.mutable_global_span().is_some() {
            return Err(reject("CTFE cannot access global val bindings"));
        }
        for instruction in eir.instruction_stream() {
            match instruction {
                ExprInst::Call { callee, .. } => match callee {
                    Callee::Indirect { .. } => {
                        return Err(reject("CTFE cannot make indirect calls"));
                    }
                    Callee::Function(index) => {
                        pending.push((Callable::Function(*index), chain.clone()))
                    }
                    Callee::Interface(index) => {
                        pending.push((Callable::Interface(*index), chain.clone()))
                    }
                    Callee::Builtin(_) => {}
                },
                ExprInst::Intrinsic {
                    op:
                        Intrinsic::ThreadCancelled
                        | Intrinsic::ThreadStart
                        | Intrinsic::ThreadWait
                        | Intrinsic::Atomic { .. },
                    ..
                } => return Err(reject("CTFE cannot start threads or access atomic storage")),
                ExprInst::Intrinsic {
                    op: Intrinsic::Address { .. },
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
