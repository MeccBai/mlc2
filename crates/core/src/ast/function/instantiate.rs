use crate::ast::symbols::Resolution;
use std::{cell::RefCell, collections::HashMap, rc::Rc};

use super::{FuncBody, Interface};
use crate::ast::{
    GenericIndex, TypeIndex,
    arena::{FuncIndex, InterfaceIndex},
    config::{Config, FileId},
    symbol_name::SymbolName,
    symbols::SymbolTable,
};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::Span;
mod body;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstanceIndex {
    Type(TypeIndex),
    Function(FuncIndex),
    Interface(InterfaceIndex),
    Requirement,
}

/// A shared recursion registry. No borrow is held while parsing a nested body.
pub type InstantiationActives = Rc<RefCell<HashMap<(FileId, String), InstanceIndex>>>;

fn arguments(
    config: &mut Config,
    names: &[String],
    indices: &HashMap<String, GenericIndex>,
    params: &HashMap<GenericIndex, TypeIndex>,
    symbols: &mut dyn Resolution,
    actives: &InstantiationActives,
    span: Span,
) -> Option<Vec<String>> {
    if config.is_poisoned() {
        return None;
    }
    let mut arguments = Vec::with_capacity(names.len());
    for name in names {
        let Some(index) = indices.get(name) else {
            config.submit_error(
                CompileError::Resolve(crate::diagnostic::error::ResolveError::UnknownGeneric),
                span,
            );
            return None;
        };
        let Some(&ty) = params.get(index) else {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::GenericCountMismatch),
                span,
            );
            return None;
        };
        if !index.check_bound(ty, params, config, symbols, actives, span) {
            return None;
        }
        arguments.push(ty.format(symbols));
    }
    Some(arguments)
}

fn substitute(
    config: &mut Config,
    ty: TypeIndex,
    params: &HashMap<GenericIndex, TypeIndex>,
    symbols: &mut dyn Resolution,
    actives: &InstantiationActives,
    span: Span,
) -> Option<TypeIndex> {
    if ty.is_empty() {
        Some(ty)
    } else {
        ty.instantiation(config, params, symbols, Some(actives), span)
    }
}

fn signature(
    config: &mut Config,
    parameters: &mut [(TypeIndex, String)],
    returns: &mut Option<TypeIndex>,
    generics: &HashMap<GenericIndex, TypeIndex>,
    symbols: &mut dyn Resolution,
    actives: &InstantiationActives,
    span: Span,
) -> Option<()> {
    for (ty, _) in parameters {
        *ty = substitute(config, *ty, generics, symbols, actives, span)?;
    }
    if let Some(ty) = returns {
        *ty = substitute(config, *ty, generics, symbols, actives, span)?;
    }
    Some(())
}

impl FuncIndex {
    pub fn instantiation(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        symbols: &mut dyn Resolution,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> FuncIndex {
        self.instantiate_with_consts(config, params, Default::default(), symbols, actives, span)
    }

    pub(crate) fn instantiate_with_consts(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        constants: crate::ast::const_generic::ConstArguments,
        symbols: &mut dyn Resolution,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> FuncIndex {
        let exported = symbols.get_function(self, true).exported;
        crate::ast::symbols::owner::in_owner(
            config,
            symbols,
            self.file_id(),
            exported,
            span,
            |config, symbols| {
                crate::ast::const_generic::with_arguments(config, constants, |config| {
                    self.instantiate_local(config, params, symbols, actives, span)
                })
            },
        )
        .unwrap_or_else(FuncIndex::empty)
    }

    fn instantiate_local(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        symbols: &mut dyn Resolution,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> FuncIndex {
        let local = InstantiationActives::default();
        let actives = actives.unwrap_or(&local);
        let template = symbols.get_function(self, true).clone();
        if template.const_generics.len() != config.const_arguments.len() {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::GenericCountMismatch),
                span,
            );
            return FuncIndex::empty();
        }
        let Some(mut args) = arguments(
            config,
            &template.generics,
            &template.generic_map,
            params,
            symbols,
            actives,
            span,
        ) else {
            return FuncIndex::empty();
        };
        args.extend(
            template.const_generics.iter().map(|param| {
                crate::ast::const_generic::key(param, &config.const_arguments, symbols)
            }),
        );
        let name = SymbolName::generic_instance(&template.name, &args);
        let key = (self.file_id(), name.clone());
        if let Some(InstanceIndex::Function(index)) = actives.borrow().get(&key) {
            return *index;
        }
        if let Some(index) = symbols.local().functions.get_by_name(&name) {
            return index;
        }
        let mut symbol = template;
        if let Some((raw_params, raw_return)) = symbol.const_signature.take() {
            symbol.const_instance = Some((
                symbol.name.clone(),
                symbol
                    .generics
                    .iter()
                    .map(|name| params[&symbol.generic_map[name]])
                    .collect(),
                symbol
                    .const_generics
                    .iter()
                    .map(|param| config.const_arguments[&param.name].1.clone())
                    .collect(),
            ));
            let types = symbol
                .generic_map
                .iter()
                .map(|(name, id)| (name.clone(), params[id]))
                .collect();
            (symbol.params, symbol.ret_type) =
                super::bindings::signature(config, raw_params, raw_return, &types, symbols);
            if symbol.exported {
                crate::ast::types::visibility::check_exported_types(
                    config,
                    symbols,
                    symbol
                        .params
                        .iter()
                        .map(|(ty, _)| *ty)
                        .chain(symbol.ret_type),
                    span,
                );
            }
            if config.is_poisoned() {
                return FuncIndex::empty();
            }
        } else if signature(
            config,
            &mut symbol.params,
            &mut symbol.ret_type,
            params,
            symbols,
            actives,
            span,
        )
        .is_none()
        {
            return FuncIndex::empty();
        }

        crate::ast::linear::build::environment::validate(
            config,
            &symbol.params,
            symbol.environment,
            symbols,
            span,
        );
        if config.is_poisoned() {
            return FuncIndex::empty();
        }
        symbol.name = name.clone();
        symbol.generics.clear();
        symbol.generic_map.clear();
        symbol.const_generics.clear();
        let index = symbols.local_mut().functions.insert(name.clone(), symbol);
        if symbols.get_function_regular(index).builtin().is_some() {
            return index;
        }
        actives
            .borrow_mut()
            .insert(key.clone(), InstanceIndex::Function(index));
        let body = FuncBody::instantiation(config, index, self, params, symbols, actives, span);
        actives.borrow_mut().remove(&key);
        if config.is_poisoned() {
            symbols.local_mut().functions.forget_name(&name);
            return FuncIndex::empty();
        }
        symbols.local_mut().function_instances.insert(index, body);
        index
    }
}

impl InterfaceIndex {
    pub fn instantiation(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        symbols: &mut dyn Resolution,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> InterfaceIndex {
        let exported = symbols.get_interface(self, true).exported;
        crate::ast::symbols::owner::in_owner(
            config,
            symbols,
            self.file_id(),
            exported,
            span,
            |config, symbols| self.instantiate_local(config, params, symbols, actives, span),
        )
        .unwrap_or_else(InterfaceIndex::empty)
    }

    fn instantiate_local(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        symbols: &mut dyn Resolution,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> InterfaceIndex {
        let local = InstantiationActives::default();
        let actives = actives.unwrap_or(&local);
        let template = symbols.get_interface(self, true).clone();
        let Some(args) = arguments(
            config,
            &template.generics,
            &template.generic_map,
            params,
            symbols,
            actives,
            span,
        ) else {
            return InterfaceIndex::empty();
        };
        let name = SymbolName::generic_instance(&template.name, &args);
        let key = (self.file_id(), name.clone());
        if let Some(InstanceIndex::Interface(index)) = actives.borrow().get(&key) {
            return *index;
        }
        if let Some(index) = symbols.local().interfaces.get_by_name(&name) {
            return index;
        }
        let mut symbol = template;
        symbol.name = name.clone();
        if signature(
            config,
            &mut symbol.params,
            &mut symbol.ret_type,
            params,
            symbols,
            actives,
            span,
        )
        .is_none()
        {
            return InterfaceIndex::empty();
        }
        crate::ast::linear::build::environment::validate(
            config,
            &symbol.params,
            symbol.environment,
            symbols,
            span,
        );
        if config.is_poisoned() {
            return InterfaceIndex::empty();
        }
        let Some(owner) = substitute(config, symbol.owner, params, symbols, actives, span) else {
            return InterfaceIndex::empty();
        };
        symbol.owner = owner;
        symbol.receiver_type = symbol
            .has_self
            .then(|| owner.make_ref(symbols, symbol.mutable));

        symbol.generics.clear();
        symbol.generic_map.clear();
        let index = symbols.local_mut().interfaces.insert(name.clone(), symbol);
        actives
            .borrow_mut()
            .insert(key.clone(), InstanceIndex::Interface(index));
        let body = Interface::instantiation(config, index, self, params, symbols, actives, span);
        actives.borrow_mut().remove(&key);
        if config.is_poisoned() {
            symbols.local_mut().interfaces.forget_name(&name);
            return InterfaceIndex::empty();
        }
        symbols.local_mut().interface_instances.insert(index, body);
        index
    }
}
