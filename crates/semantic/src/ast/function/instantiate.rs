use crate::ast::gsir::{signature, substitute};
use crate::ast::symbols::Request;
use crate::ast::symbols::Resolution;
use crate::ast::symbols::SymbolLookup;
use std::collections::HashMap;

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

pub type InstanceIndex = mlc_instance::signature::InstanceIndex;
pub type Template = mlc_instance::signature::Template;
pub type InstanceKey = mlc_instance::signature::InstanceKey;
pub type InstantiationActives = mlc_instance::signature::InstantiationActives;
fn arguments(
    config: &mut Config,
    names: &[String],
    indices: &HashMap<String, GenericIndex>,
    params: &HashMap<GenericIndex, TypeIndex>,
    symbols: &mut dyn Resolution,
    span: Span,
) -> Option<Vec<TypeIndex>> {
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
        if !crate::ast::constraints::validate(config, symbols, *index, ty, params, span) {
            return None;
        }
        arguments.push(ty);
    }
    Some(arguments)
}

fn instantiate_in_owner<T>(
    config: &mut Config,
    symbols: &mut dyn Resolution,
    owner: FileId,
    exported: bool,
    constants: crate::ast::const_generic::ConstArguments,
    span: Span,
    instantiate: impl FnOnce(&mut Config, &mut dyn Resolution) -> T,
) -> Option<T> {
    let local = symbols.current_symbols().file_id() == owner;
    crate::ast::symbols::owner::in_owner(
        config,
        symbols,
        owner,
        exported,
        span,
        |config, symbols| {
            crate::ast::const_generic::with_arguments(config, constants, |config| {
                if local {
                    config.with_instance_site(span, |c| instantiate(c, symbols))
                } else {
                    instantiate(config, symbols)
                }
            })
        },
    )
}

fn callable_key(
    config: &mut Config,
    template: Template,
    generics: &[String],
    generic_map: &HashMap<String, GenericIndex>,
    const_generics: &[crate::ast::const_generic::ConstParam],
    params: &HashMap<GenericIndex, TypeIndex>,
    symbols: &mut dyn Resolution,
    span: Span,
) -> Option<InstanceKey> {
    if const_generics.len() != config.const_arguments().len() {
        config.submit_error(
            CompileError::IllegalUse(IllegalUseError::GenericCountMismatch),
            span,
        );
        return None;
    }
    let args = arguments(config, generics, generic_map, params, symbols, span)?;
    Some(InstanceKey::new(
        template,
        args,
        const_generics,
        config.const_arguments(),
    ))
}

fn link_name(
    key: &InstanceKey,
    name: &str,
    params: &[crate::ast::const_generic::ConstParam],
    config: &dyn crate::ast::config::Evaluation,
    symbols: &dyn SymbolLookup,
) -> String {
    let args =
        key.types
            .iter()
            .map(|ty| ty.format(symbols))
            .chain(params.iter().map(|param| {
                crate::ast::const_generic::key(param, config.const_arguments(), symbols)
            }))
            .collect::<Vec<_>>();
    SymbolName::generic_instance(name, &args)
}

pub trait FunctionInstantiation: Sized {
    fn instantiation(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        symbols: &mut dyn Resolution,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> FuncIndex;
    fn instantiate_with_consts(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        constants: crate::ast::const_generic::ConstArguments,
        symbols: &mut dyn Resolution,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> FuncIndex;
    fn instantiate_local(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        symbols: &mut dyn Resolution,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> FuncIndex;
}
impl FunctionInstantiation for FuncIndex {
    fn instantiation(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        symbols: &mut dyn Resolution,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> FuncIndex {
        self.instantiate_with_consts(config, params, Default::default(), symbols, actives, span)
    }

    fn instantiate_with_consts(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        constants: crate::ast::const_generic::ConstArguments,
        symbols: &mut dyn Resolution,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> FuncIndex {
        mlc_syntax::stack::instantiation(config.current_file());
        let exported = symbols.get_function(self, true).exported;
        instantiate_in_owner(
            config,
            symbols,
            self.file_id(),
            exported,
            constants,
            span,
            |config, symbols| {
                let template = symbols.get_function(self, true);
                if !template.constant {
                    return self.instantiate_local(config, params, symbols, actives, span);
                }
                let types = template.generics.iter()
                    .filter_map(|name| template.generic_map.get(name).and_then(|id| params.get(id)).copied())
                    .collect::<Vec<_>>();
                match crate::ast::symbols::owner::definition_site(symbols, types, |symbols| {
                    self.instantiate_local(config, params, symbols, actives, span)
                }) {
                    Ok(index) => index,
                    Err(ty) => {
                        let name = &symbols.get_function(self, true).name;
                        config.submit_error(CompileError::IllegalUse(IllegalUseError::ConstantEvaluation {
                            reason: format!("CTFE type argument `{ty}` is not visible in the module declaring `{name}`. Import the type or expose it through a visible alias or re-export"),
                        }), span);
                        FuncIndex::empty()
                    }
                }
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
        let Some(key) = callable_key(
            config,
            Template::Function(self),
            &template.generics,
            &template.generic_map,
            &template.const_generics,
            params,
            symbols,
            span,
        ) else {
            return FuncIndex::empty();
        };
        if let Some(InstanceIndex::Function(index)) = actives.get(&key) {
            return index;
        }
        let lease = match crate::ast::symbols::claim(symbols, &key, config) {
            Request::Build(lease) => lease,
            Request::Use(InstanceIndex::Function(index)) => return index,
            Request::Failed => return FuncIndex::empty(),
            _ => unreachable!(),
        };
        let name = link_name(
            &key,
            &template.name,
            &template.const_generics,
            config,
            symbols,
        );
        let mut symbol = template;
        // Host specialization needs all template arguments, even when the
        // declaration only has type parameters and no deferred signature.
        if symbol.constant {
            symbol.const_instance = Some((
                symbol.name.clone(),
                key.types.clone(),
                key.constants
                    .iter()
                    .map(|(_, value)| value.clone())
                    .collect(),
            ));
        }
        if let Some((raw_params, raw_return)) = symbol.const_signature.take() {
            let types = symbol
                .generic_map
                .iter()
                .map(|(name, id)| (name.clone(), params[id]))
                .collect();
            (symbol.params, symbol.ret_type) = config.with_definition_spans(|config| {
                super::bindings::signature(config, raw_params, raw_return, &types, symbols)
            });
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

        super::bindings::expand_args(&mut symbol.params, &mut symbol.parameter_bindings, symbols);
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
        let index = symbols
            .edit_symbols()
            .insert_function_instance(name.clone(), symbol);
        if symbols.get_function_regular(index).builtin().is_some() {
            symbols
                .edit_symbols()
                .register_instance(key, InstanceIndex::Function(index));
            if let Some(owner) = lease {
                owner.complete(InstanceIndex::Function(index));
            }
            return index;
        }
        // Macro consumers need the checked body. Publishing just the signature
        // would let another worker observe a partially constructed expansion.
        let expansion = mlc_syntax::language::is_macro_body(&name);
        if !expansion && let Some(owner) = &lease {
            owner.publish(InstanceIndex::Function(index));
        }
        actives.insert(key.clone(), InstanceIndex::Function(index));
        let suppressed = symbols
            .get_function_regular(index)
            .attributes
            .contains(&crate::ast::attribute::FuncAttribute::NoWarning);
        let body = config.with_warning_scope(suppressed, |config| {
            config.with_definition_spans(|config| {
                body::instantiate_function(config, index, self, params, symbols, actives, span)
            })
        });
        actives.remove(&key);
        if config.is_poisoned() {
            symbols.edit_symbols().forget_function(&name);
            return FuncIndex::empty();
        }
        symbols
            .edit_symbols()
            .register_instance(key, InstanceIndex::Function(index));
        symbols.edit_symbols().store_function(index, body);
        if !expansion {
            symbols.instance_ready(crate::ast::linear::Callable::Function(index));
        }
        if let Some(owner) = lease {
            owner.complete(InstanceIndex::Function(index));
        }
        index
    }
}

pub trait InterfaceInstantiation: Sized {
    fn instantiation(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        symbols: &mut dyn Resolution,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> InterfaceIndex;
    fn instantiate_with_consts(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        constants: crate::ast::const_generic::ConstArguments,
        symbols: &mut dyn Resolution,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> InterfaceIndex;
    fn instantiate_local(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        symbols: &mut dyn Resolution,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> InterfaceIndex;
}
impl InterfaceInstantiation for InterfaceIndex {
    fn instantiation(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        symbols: &mut dyn Resolution,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> InterfaceIndex {
        self.instantiate_with_consts(config, params, Default::default(), symbols, actives, span)
    }

    fn instantiate_with_consts(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        constants: crate::ast::const_generic::ConstArguments,
        symbols: &mut dyn Resolution,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> InterfaceIndex {
        mlc_syntax::stack::instantiation(config.current_file());
        let exported = symbols.get_interface(self, true).exported;
        instantiate_in_owner(
            config,
            symbols,
            self.file_id(),
            exported,
            constants,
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
        let Some(key) = callable_key(
            config,
            Template::Interface(self),
            &template.generics,
            &template.generic_map,
            &template.const_generics,
            params,
            symbols,
            span,
        ) else {
            return InterfaceIndex::empty();
        };
        if let Some(InstanceIndex::Interface(index)) = actives.get(&key) {
            return index;
        }
        let lease = match crate::ast::symbols::claim(symbols, &key, config) {
            Request::Build(lease) => lease,
            Request::Use(InstanceIndex::Interface(index)) => return index,
            Request::Failed => return InterfaceIndex::empty(),
            _ => unreachable!(),
        };
        let name = link_name(
            &key,
            &template.name,
            &template.const_generics,
            config,
            symbols,
        );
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
        super::bindings::expand_args(&mut symbol.params, &mut symbol.parameter_bindings, symbols);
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

        symbol.generics.clear();
        symbol.generic_map.clear();
        symbol.const_generics.clear();
        let index = symbols
            .edit_symbols()
            .insert_interface_instance(name.clone(), symbol);
        if let Some(owner) = &lease {
            owner.publish(InstanceIndex::Interface(index));
        }
        actives.insert(key.clone(), InstanceIndex::Interface(index));
        let suppressed = symbols
            .get_interface_regular(index)
            .attributes
            .contains(&crate::ast::attribute::FuncAttribute::NoWarning);
        let body = config.with_warning_scope(suppressed, |config| {
            config.with_definition_spans(|config| {
                body::instantiate_interface(config, index, self, params, symbols, actives, span)
            })
        });
        actives.remove(&key);
        if config.is_poisoned() {
            symbols.edit_symbols().forget_interface(&name);
            return InterfaceIndex::empty();
        }
        symbols
            .edit_symbols()
            .register_instance(key, InstanceIndex::Interface(index));
        symbols.edit_symbols().store_interface(index, body);
        symbols.instance_ready(crate::ast::linear::Callable::Interface(index));
        if let Some(owner) = lease {
            owner.complete(InstanceIndex::Interface(index));
        }
        index
    }
}
