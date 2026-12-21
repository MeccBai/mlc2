use crate::ast::symbols::Resolution;
use std::collections::HashMap;

use super::UnitType;
use crate::ast::{
    GenericIndex, TypeIndex, config::Config, function::InstantiationActives, generic::UnitIndex,
    symbol_name::SymbolName, symbols::SymbolTable, types::CompileType,
};
use crate::parser::out::Span;

/// A type application whose arguments are still symbolic. Keep the template
/// identity and arguments even when the Unit is empty or ignores an argument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitApplication {
    pub template: UnitIndex,
    pub template_name: String,
    pub arguments: Vec<TypeIndex>,
    pub(crate) constants: crate::ast::const_generic::ConstArguments,
    pub(crate) const_keys: Vec<String>,
    /// Retain provenance for inference without treating a concrete instance as generic.
    pub concrete: bool,
}

impl UnitType {
    pub fn pending_application(
        template: UnitIndex,
        arguments: Vec<TypeIndex>,
        constants: crate::ast::const_generic::ConstArguments,
        symbols: &mut dyn Resolution,
    ) -> TypeIndex {
        let source = symbols.get_generic_unit(template);
        use crate::ast::function::instantiate::{InstanceIndex, InstanceKey, Template};
        let key = InstanceKey::new(
            Template::Unit(template),
            arguments.clone(),
            &source.const_generics,
            &constants,
        );
        if let Some(InstanceIndex::Type(id)) = symbols.local().instances.keys.get(&key) {
            return *id;
        }
        let const_keys = source
            .const_generics
            .iter()
            .map(|param| crate::ast::const_generic::key(param, &constants, symbols))
            .collect::<Vec<_>>();
        let args = arguments
            .iter()
            .map(|ty| ty.format(symbols))
            .chain(const_keys.iter().cloned())
            .collect::<Vec<_>>();
        let name = SymbolName::generic_instance(&source.name, &args);

        let mut unit = UnitType::empty();
        unit.resource = source.resource.clone();
        unit.name = name.clone();
        unit.attributes = source.attributes.clone();
        unit.exported = source.exported;
        unit.application = Some(UnitApplication {
            template,
            template_name: source.name.clone(),
            arguments,
            constants,
            const_keys,
            concrete: false,
        });
        let id = symbols
            .local_mut()
            .types
            .insert_instance(name, CompileType::Unit(unit));
        symbols
            .local_mut()
            .instances
            .keys
            .insert(key, InstanceIndex::Type(id));
        id
    }
}

impl UnitApplication {
    pub fn instantiation(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        symbols: &mut dyn Resolution,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> Option<TypeIndex> {
        let arguments = self
            .arguments
            .into_iter()
            .map(|ty| ty.instantiation(config, params, symbols, actives, span))
            .collect::<Option<Vec<_>>>()?;
        use crate::ast::types::pack;
        let arguments = pack::expand(arguments, symbols);
        if arguments.iter().any(|ty| ty.is_generic(symbols)) {
            return Some(UnitType::pending_application(
                self.template,
                arguments,
                self.constants,
                symbols,
            ));
        }
        let mut template = self.template;
        let mut unit = symbols.get_generic_unit(template).clone();
        if unit.is_tuple() && arguments.len() != unit.generics.len() {
            if arguments.is_empty() {
                return Some(super::tuple::empty(symbols));
            }
            template = super::tuple::template(symbols, arguments.len());
            unit = symbols.get_generic_unit(template).clone();
        }
        let arguments = pack::bind(
            config,
            arguments,
            unit.generics.len(),
            pack::trailing(&unit.generics, &unit.generic_map, symbols),
            span,
            symbols,
        )?;
        // Retain outer bindings alongside this Unit's own parameter bindings.
        let mut merged = params.clone();
        for (name, ty) in unit.generics.iter().zip(arguments) {
            merged.insert(unit.generic_map[name], ty);
        }
        unit.instantiate_with_consts(
            config,
            &merged,
            self.constants,
            symbols,
            actives,
            span,
            template.file_id(),
        )
    }
}
