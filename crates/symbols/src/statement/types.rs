use super::{StatementContext, StatementView};
use mlc_core::{
    CompileType, CompilerTypes, GenericIndex, Model, Storage, TypeIndex,
    signature::{FuncSymbol, InterfaceSymbol},
    unit::UnitType,
};
use std::collections::HashMap;
/// The generic names visible while resolving a declaration or a body.
/// Template contexts yield symbolic types; instantiated bodies yield concrete bindings.
pub trait TypeContext {
    fn statement_context(&self) -> Option<&dyn StatementView> {
        None
    }
    fn resolve_generic(
        &self,
        name: &str,
        symbols: &mut dyn Storage<CompilerTypes>,
    ) -> Option<TypeIndex>;
}

pub struct EmptyContext;
impl TypeContext for EmptyContext {
    fn resolve_generic(&self, _: &str, _: &mut dyn Storage<CompilerTypes>) -> Option<TypeIndex> {
        None
    }
}

impl TypeContext for HashMap<String, TypeIndex> {
    fn resolve_generic(&self, name: &str, _: &mut dyn Storage<CompilerTypes>) -> Option<TypeIndex> {
        self.get(name).copied()
    }
}

impl TypeContext for HashMap<String, GenericIndex> {
    fn resolve_generic(
        &self,
        name: &str,
        symbols: &mut dyn Storage<CompilerTypes>,
    ) -> Option<TypeIndex> {
        let index = *self.get(name)?;
        Some(symbols.insert_type(
            CompilerTypes::generic_name(index),
            CompileType::Generic(index),
        ))
    }
}

impl TypeContext for StatementContext {
    fn statement_context(&self) -> Option<&dyn StatementView> {
        Some(self)
    }
    fn resolve_generic(
        &self,
        name: &str,
        symbols: &mut dyn Storage<CompilerTypes>,
    ) -> Option<TypeIndex> {
        self.type_bindings()
            .resolve_generic(name, symbols)
            .or_else(|| self.generic_parameters.resolve_generic(name, symbols))
    }
}

impl TypeContext for FuncSymbol {
    fn resolve_generic(
        &self,
        name: &str,
        symbols: &mut dyn Storage<CompilerTypes>,
    ) -> Option<TypeIndex> {
        self.generic_map.resolve_generic(name, symbols)
    }
}

impl TypeContext for InterfaceSymbol {
    fn resolve_generic(
        &self,
        name: &str,
        symbols: &mut dyn Storage<CompilerTypes>,
    ) -> Option<TypeIndex> {
        self.generic_map.resolve_generic(name, symbols)
    }
}

impl TypeContext for UnitType {
    fn resolve_generic(
        &self,
        name: &str,
        symbols: &mut dyn Storage<CompilerTypes>,
    ) -> Option<TypeIndex> {
        self.aliases
            .iter()
            .find(|a| a.name == name)
            .map(|a| a.member_type)
            .or_else(|| self.generic_map.resolve_generic(name, symbols))
    }
}
