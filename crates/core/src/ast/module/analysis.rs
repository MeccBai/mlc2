use super::*;
use crate::ast::symbols::Resolution;
use crate::ast::types::ValueType;
use crate::ast::{
    function::{FuncBody, Interface},
    statement::Binding,
};
use crate::diagnostic::error::{CompileError, IllegalUseError};

pub(super) fn parse(
    mut config: &mut Config,
    mut symbols: &mut dyn Resolution,
    pending: PendingBodies,
) -> Vec<Function> {
    let PendingBodies {
        globals,
        functions: temp_funcs,
        interfaces: temp_interfaces,
    } = pending;
    let mut body = Vec::new();
    let mut initializers = Ok(crate::ast::linear::GlobalInitializers::default());
    for (order, mut variable) in globals.into_iter().enumerate() {
        if config.is_poisoned() {
            break;
        }
        let kind = variable.value_type;
        if kind == ValueType::Flex {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::MutableGlobal),
                variable.name_span,
            );
            break;
        }
        let type_span = variable
            .ty
            .as_ref()
            .map_or(variable.initializer.1, |ty| ty.1);
        let qualified = config.symbol_name(&variable.name);
        let name = std::mem::replace(&mut variable.name, qualified);
        let Some(declaration) = Binding::declare(config, variable, symbols, None) else {
            break;
        };
        if declaration.binding.var_type.is_async(symbols) {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::AsyncStorage),
                type_span,
            );
            break;
        }
        if kind == ValueType::Final && declaration.binding.var_type.is_ref(symbols) {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::GlobalReference),
                type_span,
            );
            break;
        }
        if let Ok(globals) = &mut initializers {
            match declaration.initializer {
                Ok(initializer) => globals.push(&declaration.binding, initializer),
                Err(error) => initializers = Err(error),
            }
        }
        symbols
            .local_mut()
            .globals
            .insert(name, (order, declaration.binding));
    }

    if !config.is_poisoned() {
        symbols.local_mut().global_initializers = initializers;
    }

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
