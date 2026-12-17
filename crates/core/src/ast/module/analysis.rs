use super::*;
use crate::ast::function::{FuncBody, Interface};
use crate::ast::symbols::Resolution;
pub(super) fn parse(
    config: &mut Config,
    symbols: &mut dyn Resolution,
    pending: PendingBodies,
) -> Vec<Function> {
    let PendingBodies {
        globals,
        functions: temp_funcs,
        interfaces: temp_interfaces,
    } = pending;
    global_initializer::declare(config, symbols, globals);
    let functions = bodies(config, symbols, temp_funcs, temp_interfaces);
    if !config.is_poisoned() && !config.ctfe_worker {
        global_initializer::check(config, symbols, &functions);
    }
    functions
}

fn bodies(
    mut config: &mut Config,
    mut symbols: &mut dyn Resolution,
    temp_funcs: Vec<PendingFunction>,
    temp_interfaces: Vec<PendingInterface>,
) -> Vec<Function> {
    let mut body = Vec::new();
    temp_funcs.into_iter().for_each(|(index, temp_body)| {
        if config.is_poisoned() {
            return;
        }
        if temp_body.is_none() {
            return;
        }
        match index {
            EnumBool::True(func_index) => {
                let func_body = FuncBody::new(&mut config, func_index, temp_body, &mut symbols);
                body.push(Function::Func(func_body));
            }
            EnumBool::False(_) => {}
        }
    });

    temp_interfaces.into_iter().for_each(|(index, temp_body)| {
        if config.is_poisoned() {
            return;
        }
        if temp_body.is_none() {
            return;
        }
        match index {
            EnumBool::True(interface_index) => {
                let interface_body =
                    Interface::new(&mut config, interface_index, temp_body, &mut symbols);
                body.push(Function::Interface(interface_body));
            }
            EnumBool::False(_) => {}
        }
    });

    let mut functions = symbols
        .local()
        .function_instances
        .values()
        .cloned()
        .collect::<Vec<_>>();
    functions.sort_by_key(|body| symbols.get_function_regular(body.symbol).name.clone());
    body.extend(functions.into_iter().map(Function::Func));
    let mut interfaces = symbols
        .local()
        .interface_instances
        .values()
        .cloned()
        .collect::<Vec<_>>();
    interfaces.sort_by_key(|body| symbols.get_interface_regular(body.symbol).name.clone());
    body.extend(interfaces.into_iter().map(Function::Interface));

    body
}
