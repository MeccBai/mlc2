use crate::ast::ops::*;
use crate::ast::symbols::SymbolLookup;
use crate::ast::{
    GenericIndex, TypeIndex,
    arena::get_ident,
    attribute::{Attribute, UnitAttribute},
    config::Config,
    function::bindings,
    symbol_name::SymbolName,
    symbols::Resolution,
    types::resolve_type,
};
use mlc_type::CompileType::Unit;

use crate::diagnostic::error::{CAbiError, CompileError, IllegalUseError};
use crate::diagnostic::ice::ice;
use crate::parser::out::{Span, TempUnit};
use crate::visibility::TempVisibilityExt;
use std::collections::HashMap;

mod application;
mod deconstruct;
pub mod resource;
pub mod tuple;
pub use application::{PendingApplication, UnitApplicationOps};
pub use deconstruct::prepare_deconstructs;

use deconstruct::GenerateDeconstruct;
pub use mlc_core::unit::UnitType;
pub use mlc_core::unit::{Deconstruct, DropMember, UnitApplication, UnitMember};

pub trait UnitTypeOps: Sized {
    fn finalize(
        config: &mut Config,
        prototype: TempUnit,
        symbols: &mut dyn Resolution,
    ) -> (Self, Span);
    fn check_layout(
        root: crate::ast::TypeIndex,
        config: &mut Config,
        symbols: &dyn SymbolLookup,
        span: Span,
    );
    fn dump(&self, arena: &(impl crate::ast::types::TypeLookup + ?Sized)) -> String;
    fn instantiation(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        symbols: &mut dyn Resolution,
        actives: Option<&crate::ast::function::InstantiationActives>,
        span: Span,
    ) -> Option<TypeIndex>;
    fn instantiate_with_consts(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        constants: crate::ast::const_generic::ConstArguments,
        symbols: &mut dyn Resolution,
        actives: Option<&crate::ast::function::InstantiationActives>,
        span: Span,
        owner: crate::ast::config::FileId,
    ) -> Option<TypeIndex>;

    fn generic_instance_name(
        &self,
        arena: &(impl crate::ast::types::TypeLookup + ?Sized),
        params: &HashMap<GenericIndex, TypeIndex>,
    ) -> String;
}

impl UnitTypeOps for UnitType {
    fn finalize(
        config: &mut Config,
        prototype: TempUnit,
        symbols: &mut dyn Resolution,
    ) -> (Self, Span) {
        let name_span = prototype.name_span;
        let mut this = UnitType {
            dispatch: None,
            resource: prototype.resource.map(Into::into),
            const_generics: vec![],
            const_members: vec![],
            variant: prototype.is_union.then(|| super::UnionType {
                propagate: prototype.propagate,
                candidates: Vec::new(),
            }),
            deconstruct: None,
            application: None,
            name: prototype.name,
            attributes: UnitAttribute::parse(config, prototype.attributes, name_span),
            aliases: Vec::new(),
            members: Vec::new(),
            generics: Vec::new(),
            generic_map: HashMap::new(),
            exported: prototype.visibility.normal_export(config, &name_span),
        };
        if prototype
            .macro_units
            .iter()
            .any(|(path, _)| path.segments == crate::ast::builtins::UNSAFE_MARKER)
        {
            this.attributes.insert(UnitAttribute::Unsafe);
        }
        if this.attributes.contains(&UnitAttribute::Cabi) && !prototype.generics.is_empty() {
            crate::ast::attribute::validate::reject(config, CAbiError::GenericUnit, name_span);
            return (this, name_span);
        }
        if !this.attributes.contains(&UnitAttribute::Cabi) {
            this.member_resort(symbols);
        }
        let (type_params, const_generics) =
            crate::ast::const_generic::split(config, prototype.generics, symbols);
        let (generics, generic_map, _bindings) =
            bindings::generics(config, "unit", &this.name, type_params, symbols);
        this.const_generics = const_generics;
        this.generics = generics;
        this.generic_map = generic_map;
        for alias in prototype.aliases {
            if this.generic_map.contains_key(&alias.name) {
                crate::ast::const_generic::invalid(
                    config,
                    &format!("Duplicate associated type `{}`", alias.name),
                    alias.name_span,
                );
                continue;
            }
            if let Some(member_type) = resolve_type(config, alias.ty, symbols, Some(&this)) {
                this.aliases.push(UnitMember {
                    name: alias.name,
                    member_type,
                    public: alias.public,
                });
            }
        }
        if !this.const_generics.is_empty() {
            this.const_members = prototype.members;
            return (this, name_span);
        }

        // Publish the generic header before resolving recursive member types.
        if !this.generics.is_empty() {
            if let Some(index) = symbols.current_symbols().unit_by_name(&this.name) {
                symbols.edit_symbols().set_unit(&index, this.clone());
            }
        }

        this.members = prototype
            .members
            .into_iter()
            .filter_map(|member| {
                let ty_index = resolve_type(config, member.ty, symbols, Some(&this))?;
                Some(UnitMember {
                    name: member.name,
                    member_type: ty_index,
                    public: member.public,
                })
            })
            .collect::<Vec<_>>();

        if let Some(variant) = &mut this.variant {
            variant.candidates = this
                .members
                .iter()
                .map(|member| member.member_type)
                .collect();
            super::union_type::validate(variant, config, symbols, name_span);
            if this.attributes.contains(&UnitAttribute::Cabi) {
                config.submit_error(
                    CompileError::IllegalUse(IllegalUseError::InvalidUnion {
                        reason: "Union cannot use C ABI".into(),
                    }),
                    name_span,
                );
            }
        }
        (this, name_span)
    }

    fn check_layout(
        root: crate::ast::TypeIndex,
        config: &mut Config,
        symbols: &dyn SymbolLookup,
        span: Span,
    ) {
        fn visit(
            ty: crate::ast::TypeIndex,
            symbols: &dyn SymbolLookup,
            active: &mut HashMap<crate::ast::TypeIndex, bool>,
        ) -> bool {
            if ty.is_empty() {
                return false;
            }
            if let Some(visiting) = active.get(&ty) {
                return *visiting;
            }
            active.insert(ty, true);
            let cyclic = match symbols.get_type(ty).unqualified(symbols) {
                super::CompileType::Unit(unit) => unit
                    .members
                    .iter()
                    .any(|member| visit(member.member_type, symbols, active)),
                super::CompileType::List(list) => visit(list.element_type, symbols, active),
                _ => false,
            };
            active.insert(ty, false);
            cyclic
        }

        // Forward declarations are placeholders until published. The declaration
        // that closes a cycle sees every edge, so do not reuse visited states.
        if !config.is_poisoned() && visit(root, symbols, &mut HashMap::new()) {
            config.submit_error(
                crate::diagnostic::error::CompileError::IllegalUse(
                    crate::diagnostic::error::IllegalUseError::RecursiveUnitLayout,
                ),
                span,
            );
        }
    }

    fn dump(&self, _arena: &(impl crate::ast::types::TypeLookup + ?Sized)) -> String {
        let unit_name = self.format();
        format!("unit:{},members: {:?}", unit_name, self.members)
    }

    fn instantiation(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        symbols: &mut dyn Resolution,
        actives: Option<&crate::ast::function::InstantiationActives>,
        span: Span,
    ) -> Option<TypeIndex> {
        let owner = self
            .application
            .as_ref()
            .map(|app| app.template.file_id())
            .or_else(|| {
                self.generic_map
                    .values()
                    .next()
                    .map(|index| index.file_id())
            })
            .unwrap_or(config.file_id());
        self.instantiate_with_consts(
            config,
            params,
            Default::default(),
            symbols,
            actives,
            span,
            owner,
        )
    }

    fn instantiate_with_consts(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        constants: crate::ast::const_generic::ConstArguments,
        symbols: &mut dyn Resolution,
        actives: Option<&crate::ast::function::InstantiationActives>,
        span: Span,
        owner: crate::ast::config::FileId,
    ) -> Option<TypeIndex> {
        mlc_syntax::stack::instantiation(config.current_file());
        let exported = self.exported;
        crate::ast::symbols::owner::in_owner(
            config,
            symbols,
            owner,
            exported,
            span,
            |config, symbols| {
                crate::ast::const_generic::with_arguments(config, constants, |config| {
                    self.instantiate_local(config, params, symbols, actives, span)
                })
            },
        )
        .flatten()
    }

    fn generic_instance_name(
        &self,
        arena: &(impl crate::ast::types::TypeLookup + ?Sized),
        params: &HashMap<GenericIndex, TypeIndex>,
    ) -> String {
        if let Some(application) = &self.application {
            let mut arguments = application
                .arguments
                .iter()
                .map(|ty| ty.generic_instance_name(arena, params))
                .collect::<Vec<_>>();
            arguments.extend(application.const_keys.iter().cloned());
            return SymbolName::generic_instance(&application.template_name, &arguments);
        }
        let elements = self
            .generics
            .iter()
            .map(|generic| {
                params
                    .get(
                        self.generic_map
                            .get(generic)
                            .unwrap_or_else(|| ice("Generic not found")),
                    )
                    .unwrap_or_else(|| ice("Generic param not found."))
                    .format(arena)
            })
            .collect::<Vec<_>>();

        SymbolName::generic_instance(&self.name, &elements)
    }
}

trait UnitInternals: Sized {
    fn member_resort(&mut self, symbols: &dyn SymbolLookup);
    fn instantiate_local(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        symbols: &mut dyn Resolution,
        actives: Option<&crate::ast::function::InstantiationActives>,
        span: Span,
    ) -> Option<TypeIndex>;
}
impl UnitInternals for UnitType {
    fn member_resort(&mut self, symbols: &dyn SymbolLookup) {
        self.members.sort_by(|a, b| {
            a.member_type
                .size(symbols)
                .cmp(&b.member_type.size(symbols))
        });
    }

    fn instantiate_local(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        symbols: &mut dyn Resolution,
        actives: Option<&crate::ast::function::InstantiationActives>,
        span: Span,
    ) -> Option<TypeIndex> {
        if let Some(application) = self.application {
            return application.instantiation(config, params, symbols, actives, span);
        }
        if self.const_generics.len() != config.const_arguments().len()
            || self
                .generics
                .iter()
                .any(|name| !params.contains_key(&self.generic_map[name]))
        {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::GenericCountMismatch),
                span,
            );
            return None;
        } else if self.generics.is_empty() && self.const_generics.is_empty() {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::NonGenericInstantiation),
                span,
            );
            return None;
        }

        let arguments = self
            .generics
            .iter()
            .map(|name| params[&self.generic_map[name]])
            .collect::<Vec<_>>();
        if arguments.iter().any(|ty| ty.is_generic(symbols)) {
            let template = symbols
                .current_symbols()
                .unit_by_name(&self.name)
                .unwrap_or_else(|| {
                    symbols
                        .edit_symbols()
                        .insert_unit(self.name.clone(), self.clone())
                });
            return Some(Self::pending_application(
                template,
                arguments,
                config.const_arguments().clone(),
                symbols,
            ));
        }

        let binding = crate::ast::function::InstantiationActives::default();
        let temp_actives = actives.unwrap_or(&binding);
        for (name, &argument) in self.generics.iter().zip(&arguments) {
            if !crate::ast::constraints::validate(
                config,
                symbols,
                self.generic_map[name],
                argument,
                params,
                span,
            ) {
                return None;
            }
        }

        let template = symbols
            .current_symbols()
            .unit_by_name(&self.name)
            .unwrap_or_else(|| {
                symbols
                    .edit_symbols()
                    .insert_unit(self.name.clone(), self.clone())
            });
        use crate::ast::function::instantiate::{InstanceIndex, InstanceKey, Template};
        let active_key = InstanceKey::new(
            Template::Unit(template),
            arguments.clone(),
            &self.const_generics,
            config.const_arguments(),
        );
        if let Some(InstanceIndex::Type(id)) = temp_actives.get(&active_key) {
            return Some(id);
        }
        use crate::ast::symbols::Request;
        let lease = match crate::ast::symbols::claim(symbols, &active_key, config) {
            Request::Build(lease) => lease,
            Request::Use(InstanceIndex::Type(index)) => return Some(index),
            Request::Failed => return None,
            _ => unreachable!(),
        };
        let mut instance_args = arguments
            .iter()
            .map(|ty| ty.format(symbols))
            .collect::<Vec<_>>();
        instance_args.extend(
            self.const_generics.iter().map(|param| {
                crate::ast::const_generic::key(param, config.const_arguments(), symbols)
            }),
        );
        let instance_name = SymbolName::generic_instance(&self.name, &instance_args);

        let ident = get_ident(&instance_name);

        let mut temp_instance = UnitType::empty();
        temp_instance.name = instance_name.clone();

        let holder_index = symbols
            .edit_symbols()
            .insert_holder(ident, Unit(temp_instance));

        temp_actives.insert(
            active_key.clone(),
            crate::ast::function::instantiate::InstanceIndex::Type(holder_index),
        );

        let mut specialize = |members: &[UnitMember]| {
            members
                .iter()
                .cloned()
                .map(|mut member| {
                    if member.member_type.is_generic(symbols) {
                        member.member_type = member.member_type.instantiation(
                            config,
                            params,
                            symbols,
                            Some(temp_actives),
                            span,
                        )?;
                    }
                    Some(member)
                })
                .collect::<Option<Vec<_>>>()
        };
        let aliases = specialize(&self.aliases);
        let new_members = if self.const_generics.is_empty() {
            specialize(&self.members)
        } else {
            let types = self
                .generic_map
                .iter()
                .map(|(name, id)| (name.clone(), params[id]))
                .collect::<HashMap<_, _>>();
            let mut types = types;
            types.extend(
                aliases
                    .iter()
                    .flatten()
                    .map(|alias| (alias.name.clone(), alias.member_type)),
            );
            self.const_members
                .iter()
                .map(|member| {
                    let member_type = config.with_definition_spans(|config| {
                        resolve_type(config, member.ty.clone(), symbols, Some(&types))
                    })?;
                    Some(UnitMember {
                        name: member.name.clone(),
                        member_type,
                        public: member.public,
                    })
                })
                .collect::<Option<Vec<UnitMember>>>()
        };
        let (Some(aliases), Some(new_members)) = (aliases, new_members) else {
            temp_actives.remove(&active_key);
            symbols.edit_symbols().forget_type(&instance_name);
            return None;
        };

        let mut instance = UnitType {
            dispatch: None,
            resource: self.resource.as_ref().map(|p| p.declaration.clone().into()),
            const_generics: vec![],
            const_members: vec![],
            variant: self.variant.as_ref().map(|v| super::UnionType {
                propagate: v.propagate,
                candidates: new_members
                    .iter()
                    .map(|member| member.member_type)
                    .collect(),
            }),
            deconstruct: None,
            application: Some(UnitApplication {
                template,
                template_name: self.name.clone(),
                arguments: super::pack::expand(arguments, symbols),
                constants: config.const_arguments().clone(),
                const_keys: instance_args
                    .into_iter()
                    .skip(self.generics.len())
                    .collect(),
                concrete: true,
            }),
            name: instance_name.clone(),
            aliases,
            members: new_members,
            attributes: self.attributes.clone(),
            generics: Vec::new(),
            generic_map: HashMap::new(),
            exported: self.exported,
        };

        instance.generate_deconstruct(symbols);
        if let Some(variant) = &instance.variant {
            super::union_type::validate(variant, config, symbols, span);
            if config.is_poisoned() {
                temp_actives.remove(&active_key);
                symbols.edit_symbols().forget_type(&instance.name);
                return None;
            }
        }
        temp_actives.remove(&active_key);
        if !self.const_generics.is_empty() {
            super::visibility::check_unit(config, symbols, &instance, span);
        }
        symbols
            .edit_symbols()
            .set_type(&holder_index, Unit(instance));
        if self.resource.is_some() && symbols.current_symbols().functions_declared() {
            resource::bind(config, symbols, holder_index);
            if config.is_poisoned() {
                return None;
            }
        }
        if !self.const_generics.is_empty() {
            Self::check_layout(holder_index, config, symbols, span);
            if config.is_poisoned() {
                symbols.edit_symbols().forget_type(&instance_name);
                return None;
            }
        }
        symbols
            .edit_symbols()
            .register_instance(active_key, InstanceIndex::Type(holder_index));
        if let Some(owner) = lease {
            owner.complete(InstanceIndex::Type(holder_index));
        }
        Some(holder_index)
    }
}
