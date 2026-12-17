use crate::ast::{
    GenericIndex, TypeIndex,
    arena::get_ident,
    attribute::{Attribute, UnitAttribute},
    config::Config,
    function::bindings,
    symbol_name::SymbolName,
    symbols::Resolution,
    types::CompileType::Unit,
    types::resolve_type,
};

use crate::diagnostic::error::{CAbiError, CompileError, IllegalUseError, ResolveError};
use crate::diagnostic::ice::ice;
use crate::parser::out::{Span, TempUnit};
use crate::visibility::TempVisibilityExt;
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
mod application;
mod deconstruct;
pub mod resource;
pub use application::UnitApplication;
pub(crate) use deconstruct::prepare_deconstructs;
pub use deconstruct::{Deconstruct, DropMember};

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub struct UnitMember {
    pub name: String,
    pub member_type: TypeIndex,
    pub public: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitType {
    pub resource: Option<resource::Policy>,
    pub const_generics: Vec<crate::ast::const_generic::ConstParam>,
    const_members: Vec<crate::parser::out::TempUnitMember>,
    pub variant: Option<super::UnionType>,
    pub deconstruct: Option<Deconstruct>,
    pub application: Option<UnitApplication>,
    pub name: String,
    pub members: Vec<UnitMember>,
    pub attributes: HashSet<UnitAttribute>,
    pub generics: Vec<String>,
    pub generic_map: HashMap<String, GenericIndex>,
    pub exported: bool,
}

impl UnitType {
    fn member_resort(&mut self, symbols: &dyn Resolution) {
        self.members.sort_by(|a, b| {
            a.member_type
                .size(symbols)
                .cmp(&b.member_type.size(symbols))
        });
    }

    pub fn finalize(
        config: &mut Config,
        prototype: TempUnit,
        symbols: &mut dyn Resolution,
    ) -> (Self, Span) {
        let name_span = prototype.name_span;
        let mut this = UnitType {
            resource: prototype.resource.map(Into::into),
            const_generics: vec![],
            const_members: vec![],
            variant: prototype.is_union.then(|| super::UnionType {
                candidates: Vec::new(),
            }),
            deconstruct: None,
            application: None,
            name: prototype.name,
            attributes: UnitAttribute::parse(config, prototype.attributes, name_span),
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
            crate::ast::const_generic::split(config, prototype.generics);
        let (generics, generic_map, _bindings) =
            bindings::generics(config, "unit", &this.name, type_params, symbols);
        this.const_generics = const_generics;
        this.generics = generics;
        this.generic_map = generic_map;
        if this.attributes.contains(&UnitAttribute::Atomic)
            && (!this.const_generics.is_empty()
                || this.variant.is_some()
                || this.attributes.contains(&UnitAttribute::Async)
                || prototype.members.len() != 1
                || prototype.members[0].public)
        {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::InvalidAtomic),
                name_span,
            );
            return (this, name_span);
        }
        if !this.const_generics.is_empty() {
            this.const_members = prototype.members;
            return (this, name_span);
        }

        // Publish the generic header before resolving recursive member types.
        if !this.generics.is_empty() {
            if let Some(index) = symbols.local().generics.units.get_by_name(&this.name) {
                symbols.local_mut().generics.units.set(&index, this.clone());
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
            variant.validate(config, symbols, name_span);
            if this.attributes.contains(&UnitAttribute::Cabi) {
                config.submit_error(
                    CompileError::IllegalUse(IllegalUseError::InvalidUnion {
                        reason: "Union cannot use C ABI".into(),
                    }),
                    name_span,
                );
            }
        }
        if this.generics.is_empty() {
            this.check_atomic(config, symbols, name_span);
        }
        (this, name_span)
    }

    fn check_atomic(&self, config: &mut Config, symbols: &dyn Resolution, span: Span) {
        if self.attributes.contains(&UnitAttribute::Atomic)
            && let Some(m) = self.members.first()
            && (!m.member_type.is_integer(symbols)
                || !matches!(m.member_type.size(symbols), 1 | 2 | 4 | 8))
        {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::InvalidAtomic),
                span,
            );
        }
    }

    pub fn empty() -> Self {
        Self {
            resource: None,
            const_generics: vec![],
            const_members: vec![],
            variant: None,
            deconstruct: None,
            application: None,
            name: String::new(),
            members: Vec::new(),
            attributes: HashSet::new(),
            generics: Vec::new(),
            generic_map: HashMap::new(),
            exported: false,
        }
    }

    pub fn format(&self) -> String {
        self.name.clone()
    }

    pub(crate) fn check_layout(
        root: crate::ast::TypeIndex,
        config: &mut Config,
        symbols: &dyn Resolution,
        span: Span,
    ) {
        fn visit(
            ty: crate::ast::TypeIndex,
            symbols: &dyn Resolution,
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

    pub fn size(&self, arena: &(impl crate::ast::types::TypeLookup + ?Sized)) -> usize {
        if let Some(variant) = &self.variant {
            return variant.size(arena);
        }
        let mut current_offset = 0;
        let mut max_align = 1;

        for member in &self.members {
            let m_size = member.member_type.size(arena);
            let m_align = member.member_type.align(arena).max(1);
            current_offset = (current_offset + m_align - 1) & !(m_align - 1);
            current_offset += m_size;
            if m_align > max_align {
                max_align = m_align;
            }
        }
        (current_offset + max_align - 1) & !(max_align - 1)
    }

    pub fn align(&self, arena: &(impl crate::ast::types::TypeLookup + ?Sized)) -> usize {
        if let Some(variant) = &self.variant {
            return variant.align(arena);
        }
        let mut max_align = 1;

        self.members.iter().for_each(|member| {
            let align = member.member_type.align(arena);
            if align > max_align {
                max_align = align;
            }
        });

        max_align
    }

    pub fn dump(&self, arena: &(impl crate::ast::types::TypeLookup + ?Sized)) -> String {
        let unit_name = self.format();
        format!("unit:{},members: {:?}", unit_name, self.members)
    }

    pub fn instantiation(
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

    pub(crate) fn instantiate_with_consts(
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
        if self.const_generics.len() != config.const_arguments.len()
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
                .local()
                .generics
                .units
                .get_by_name(&self.name)
                .unwrap_or_else(|| {
                    symbols
                        .local_mut()
                        .generics
                        .units
                        .insert(self.name.clone(), self.clone())
                });
            return Some(Self::pending_application(
                template,
                arguments,
                config.const_arguments.clone(),
                symbols,
            ));
        }

        let binding = crate::ast::function::InstantiationActives::default();
        let temp_actives = actives.unwrap_or(&binding);
        for generic in &self.generics {
            let generic = self
                .generic_map
                .get(generic)
                .unwrap_or_else(|| ice("Generic not found."));
            let Some(&argument) = params.get(generic) else {
                config.submit_error(
                    CompileError::IllegalUse(IllegalUseError::GenericCountMismatch),
                    span,
                );
                return None;
            };
            if !generic.check_bound(argument, params, config, symbols, temp_actives, span) {
                return None;
            }
        }

        let template = symbols
            .local()
            .generics
            .units
            .get_by_name(&self.name)
            .unwrap_or_else(|| {
                symbols
                    .local_mut()
                    .generics
                    .units
                    .insert(self.name.clone(), self.clone())
            });
        use crate::ast::function::instantiate::{InstanceIndex, InstanceKey, Template};
        let active_key = InstanceKey::new(
            Template::Unit(template),
            arguments.clone(),
            &self.const_generics,
            &config.const_arguments,
        );
        if let Some(InstanceIndex::Type(id)) = temp_actives.borrow().get(&active_key) {
            return Some(*id);
        }
        if let Some(InstanceIndex::Type(id)) = symbols.local().instances.get(&active_key) {
            return Some(*id);
        }
        let mut instance_args = arguments
            .iter()
            .map(|ty| ty.format(symbols))
            .collect::<Vec<_>>();
        instance_args.extend(
            self.const_generics.iter().map(|param| {
                crate::ast::const_generic::key(param, &config.const_arguments, symbols)
            }),
        );
        let instance_name = SymbolName::generic_instance(&self.name, &instance_args);

        let ident = get_ident(&instance_name);

        let mut temp_instance = UnitType::empty();
        temp_instance.name = instance_name.clone();

        let holder_index = symbols.local_mut().types.insert(ident, Unit(temp_instance));

        temp_actives.borrow_mut().insert(
            active_key.clone(),
            crate::ast::function::instantiate::InstanceIndex::Type(holder_index),
        );

        let new_members = if self.const_generics.is_empty() {
            self.members
                .iter()
                .map(|member| {
                    if member.member_type.is_generic(symbols) {
                        let new_type = member.member_type.clone().instantiation(
                            config,
                            params,
                            symbols,
                            Some(temp_actives),
                            span,
                        )?;
                        Some(UnitMember {
                            name: member.name.clone(),
                            member_type: new_type,
                            public: member.public,
                        })
                    } else {
                        Some(member.clone())
                    }
                })
                .collect::<Option<Vec<UnitMember>>>()
        } else {
            let types = self
                .generic_map
                .iter()
                .map(|(name, id)| (name.clone(), params[id]))
                .collect::<HashMap<_, _>>();
            self.const_members
                .iter()
                .map(|member| {
                    let member_type =
                        resolve_type(config, member.ty.clone(), symbols, Some(&types))?;
                    Some(UnitMember {
                        name: member.name.clone(),
                        member_type,
                        public: member.public,
                    })
                })
                .collect::<Option<Vec<UnitMember>>>()
        };
        let Some(new_members) = new_members else {
            temp_actives.borrow_mut().remove(&active_key);
            symbols.local_mut().types.forget_name(&instance_name);
            return None;
        };

        let mut instance = UnitType {
            resource: self.resource.as_ref().map(|p| p.declaration.clone().into()),
            const_generics: vec![],
            const_members: vec![],
            variant: self.variant.as_ref().map(|_| super::UnionType {
                candidates: new_members
                    .iter()
                    .map(|member| member.member_type)
                    .collect(),
            }),
            deconstruct: None,
            application: Some(UnitApplication {
                template,
                template_name: self.name.clone(),
                arguments,
                constants: config.const_arguments.clone(),
                const_keys: instance_args
                    .into_iter()
                    .skip(self.generics.len())
                    .collect(),
                concrete: true,
            }),
            name: instance_name.clone(),
            members: new_members,
            attributes: self.attributes.clone(),
            generics: Vec::new(),
            generic_map: HashMap::new(),
            exported: self.exported,
        };

        instance.check_atomic(config, symbols, span);
        instance.generate_deconstruct(symbols);
        if let Some(variant) = &instance.variant {
            variant.validate(config, symbols, span);
            if config.is_poisoned() {
                temp_actives.borrow_mut().remove(&active_key);
                symbols.local_mut().types.forget_name(&instance.name);
                return None;
            }
        }
        temp_actives.borrow_mut().remove(&active_key);
        if !self.const_generics.is_empty() {
            super::visibility::check_unit(config, symbols, &instance, span);
        }
        symbols.local_mut().types.set(&holder_index, Unit(instance));
        if self.resource.is_some() && symbols.local().functions_declared {
            resource::bind(config, symbols, holder_index);
            if config.is_poisoned() {
                return None;
            }
        }
        if !self.const_generics.is_empty() {
            Self::check_layout(holder_index, config, symbols, span);
            if config.is_poisoned() {
                symbols.local_mut().types.forget_name(&instance_name);
                return None;
            }
        }
        symbols
            .local_mut()
            .instances
            .insert(active_key, InstanceIndex::Type(holder_index));
        Some(holder_index)
    }

    pub fn has_generic(&self) -> bool {
        self.application
            .as_ref()
            .is_some_and(|application| !application.concrete)
            || !self.generics.is_empty()
            || !self.const_generics.is_empty()
    }

    pub fn generic_instance_name(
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

    pub fn get_member(&self, name: &str) -> Option<&UnitMember> {
        self.members.iter().find(|member| member.name == name)
    }
}

#[cfg(test)]
mod tests;
