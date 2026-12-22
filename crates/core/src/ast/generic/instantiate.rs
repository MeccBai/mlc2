use super::*;
use crate::ast::function::{InstantiationActives, instantiate::InstanceIndex};

impl GenericRequire {
    pub(super) fn substitute_interfaces(
        &mut self,
        config: &mut Config,
        bindings: &HashMap<GenericIndex, TypeIndex>,
        symbols: &mut dyn Resolution,
        actives: &InstantiationActives,
        span: Span,
    ) -> Option<()> {
        for rule in &mut self.requires {
            if let Constraints::Interface(interface) = rule {
                for (ty, _) in &mut interface.params {
                    *ty = ty.instantiation(config, bindings, symbols, Some(actives), span)?;
                }
                if let Some(ty) = &mut interface.ret_type {
                    *ty = ty.instantiation(config, bindings, symbols, Some(actives), span)?;
                }
            }
        }
        Some(())
    }
}

impl InterfaceRequire {
    /// Resolve a structural method against its concrete owner. A method on a
    /// template may not have a regular symbol until its first use.
    pub(crate) fn implementation(
        &self,
        config: &mut Config,
        owner: TypeIndex,
        symbols: &mut dyn Resolution,
        span: Span,
    ) -> Option<crate::ast::arena::InterfaceIndex> {
        let owner = owner.unqualified_index(symbols);
        let (index, generic) =
            crate::ast::symbols::resolver::associated_candidate(owner, &self.name, symbols)?;
        if !generic {
            return Some(index);
        }
        let method = symbols.get_interface(index, true).clone();
        let bindings = crate::infer::associated_bindings(
            config,
            &method,
            owner,
            self.params.iter().map(|p| p.0),
            span,
            symbols,
        )
        .ok()?;
        if !method.const_generics.is_empty()
            || method
                .generic_map
                .values()
                .any(|key| !bindings.contains_key(key))
        {
            return None;
        }
        let instance = index.instantiate_with_consts(
            config,
            &bindings,
            Default::default(),
            symbols,
            None,
            span,
        );
        (!instance.is_empty() && !config.is_poisoned()).then_some(instance)
    }
}

impl GenericIndex {
    pub(crate) fn check_bound(
        self,
        subject: TypeIndex,
        bindings: &HashMap<GenericIndex, TypeIndex>,
        config: &mut Config,
        symbols: &mut dyn Resolution,
        actives: &InstantiationActives,
        span: Span,
    ) -> bool {
        let requirement = symbols.get_generic(self);
        if requirement.type_pack {
            if matches!(symbols.get_type(subject), CompileType::TypePack(_)) {
                return true;
            }
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::GenericCountMismatch),
                span,
            );
            return false;
        }
        let allow_reference = requirement.allow_reference;
        let application = requirement.application.clone();
        let Some((template, arguments)) = application else {
            return self.check_bound_candidate(subject, symbols, config, span, allow_reference);
        };
        let Some(arguments) = arguments
            .into_iter()
            .map(|ty| ty.instantiation(config, bindings, symbols, Some(actives), span))
            .collect::<Option<Vec<_>>>()
        else {
            return false;
        };
        template
            .instantiate_requirement(&arguments, config, symbols, actives, span)
            .is_some_and(|instance| {
                instance.check_bound_candidate(subject, symbols, config, span, allow_reference)
            })
    }

    pub(super) fn check_bound_candidate(
        self,
        subject: TypeIndex,
        symbols: &mut dyn Resolution,
        config: &mut Config,
        span: Span,
        allow_reference: bool,
    ) -> bool {
        (allow_reference && self.matches_with_reference(subject, symbols, true))
            || self.check_and_submit(subject, symbols, config, span)
    }

    pub(crate) fn instantiate_requirement(
        self,
        arguments: &[TypeIndex],
        config: &mut Config,
        symbols: &mut dyn Resolution,
        actives: &InstantiationActives,
        span: Span,
    ) -> Option<GenericIndex> {
        mlc_syntax::stack::instantiation(config.current_file());
        let template = symbols.get_generic(self).clone();
        use crate::ast::types::pack;
        let variadic = template
            .parameters
            .last()
            .is_some_and(|id| symbols.get_generic(*id).type_pack);
        let args = pack::expand(arguments.to_vec(), symbols);
        let bound = pack::bind(
            config,
            args,
            template.parameters.len(),
            variadic,
            span,
            symbols,
        )?;
        let arguments = bound.as_slice();
        let arguments_names = arguments
            .iter()
            .map(|argument| argument.format(symbols))
            .collect::<Vec<_>>();
        let name = SymbolName::generic_instance(&format!("$require.{self:?}"), &arguments_names);
        use crate::ast::function::instantiate::{InstanceKey, Template};
        let key = InstanceKey {
            template: Template::Requirement(self),
            types: arguments.to_vec(),
            constants: vec![],
        };
        if actives.get(&key).is_some() {
            config.submit_error(
                CompileError::Resolve(ResolveError::Constraint(
                    ConstraintError::CyclicRequirements {
                        name: template.name.clone(),
                    },
                )),
                span,
            );
            return None;
        }
        use crate::ast::symbols::Request;
        let lease = match Request::claim(symbols, &key, config) {
            Request::Build(lease) => lease,
            Request::Use(InstanceIndex::Requirement(index)) => return Some(index),
            Request::Failed => return None,
            _ => unreachable!(),
        };
        actives.insert(key.clone(), InstanceIndex::Requirement(self));
        let result = (|| {
            let mut bindings = template
                .parameters
                .iter()
                .copied()
                .zip(arguments.iter().copied())
                .collect::<HashMap<_, _>>();
            for (&parameter, &argument) in template.parameters.iter().zip(arguments) {
                if !parameter.check_bound(argument, &bindings, config, symbols, actives, span) {
                    return None;
                }
            }
            let mut instance = GenericRequire::empty(name.clone());
            instance.requires = template.requires;
            // Explicit arguments are known before the concrete implementer is selected.
            for rule in &instance.requires {
                if let Constraints::Using(_, id) = rule {
                    let ty = symbols
                        .local_mut()
                        .types
                        .insert(SymbolName::generic_type(*id), CompileType::Generic(*id));
                    bindings.insert(*id, ty);
                }
            }
            instance.substitute_interfaces(config, &bindings, symbols, actives, span)?;
            Some(
                symbols
                    .local_mut()
                    .generics
                    .requires
                    .insert_instance(name, instance),
            )
        })();
        actives.remove(&key);
        if let Some(id) = result {
            symbols
                .local_mut()
                .instances
                .keys
                .insert(key, InstanceIndex::Requirement(id));
            if let Some(owner) = lease {
                owner.complete(InstanceIndex::Requirement(id));
            }
        }
        result
    }
}
