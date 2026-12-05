use super::*;
use mlc_core::ast::{
    Function,
    arena::{FuncIndex, InterfaceIndex},
    attribute::FuncAttribute,
    builtins::Builtin,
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
    let globals: HashSet<_> = package
        .arenas()
        .iter()
        .flat_map(|(_, file)| {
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
            file.globals
                .values()
                .filter(|(_, variable)| !variable.constant)
                .map(|(_, variable)| variable.as_ref() as *const _)
        })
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
        let body = match &function {
            Function::Func(body) => &body.body,
            Function::Interface(body) => &body.body,
        };
        let mut error = None;
        mlc_optimizer::visit_expressions(body, |expression| match expression {
            Expression::FuncCallE(call, ..) if call.callee.is_some() => {
                error = Some(reject("CTFE cannot make indirect calls"));
            }
            Expression::FuncCallE(call, ..) => {
                let next = match call.func {
                    EnumBool::False(index) => Callable::Function(index),
                    EnumBool::True(index) => Callable::Interface(index),
                };
                pending.push((next, chain.clone()));
            }
            Expression::VarValueE(variable, ..)
                if globals.contains(&std::rc::Rc::as_ptr(variable)) =>
            {
                error = Some(reject("CTFE cannot access global var or val bindings"));
            }
            _ => {}
        });
        if let Some(error) = error {
            return Err(error);
        }
        reachable.push(function);
    }
    Ok(reachable)
}
