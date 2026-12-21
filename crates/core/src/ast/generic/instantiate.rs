use super::*;
use crate::ast::function::{InstantiationActives, instantiate::InstanceIndex};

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
            let bindings = template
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
            for rule in &mut instance.requires {
                if let Constraints::Interface(interface) = rule {
                    for (param, _) in &mut interface.params {
                        *param =
                            param.instantiation(config, &bindings, symbols, Some(actives), span)?;
                    }
                    if let Some(ty) = &mut interface.ret_type {
                        *ty = ty.instantiation(config, &bindings, symbols, Some(actives), span)?;
                    }
                }
            }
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
