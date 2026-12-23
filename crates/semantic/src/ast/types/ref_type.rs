use crate::ast::arena::{GenericIndex, Ident, TypeArena, TypeIndex, get_ident};
use crate::ast::config::Config;
use crate::ast::ops::*;
use crate::ast::symbol_name::SymbolName;
use crate::ast::symbols::Resolution;
use crate::ast::{function, types};
use crate::ast::{
    symbols::{EnumBool, SymbolTable},
    types::CompileType,
};
use crate::parser::out::Span;
use mlc_type::CompileType::Ref;
use std::collections::HashMap;

pub type RefType = mlc_type::RefType<super::CompilerTypes>;
#[cfg(test)]
mod tests;
impl super::InstantiateType for RefType {
    fn generic_instance_name(
        &self,
        arena: &(impl types::TypeLookup + ?Sized),
        params: &HashMap<GenericIndex, TypeIndex>,
    ) -> String {
        if let CompileType::Generic(id) = arena.get_type(self.base).unqualified(arena)
            && let Some(&child) = params.get(id)
        {
            return self.substitute_base(child, arena).format(arena);
        }
        self.format_base(&self.base.generic_instance_name(arena, params))
    }
    fn instantiation(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        symbols: &mut dyn Resolution,
        actives: Option<&function::InstantiationActives>,
        span: Span,
    ) -> Option<TypeIndex> {
        let child = self
            .base
            .instantiation(config, params, symbols, actives, span)?;
        let instance = self.substitute_base(child, symbols);

        let name = instance.format(symbols);
        let ident = get_ident(&name);

        Some(symbols.insert_type(ident, Ref(instance)))
    }
}
