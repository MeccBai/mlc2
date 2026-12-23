use crate::ast::arena::{GenericIndex, TypeArena, get_ident};
use crate::ast::config::Config;
use crate::ast::ops::*;
use crate::ast::symbol_name::SymbolName;
use crate::ast::symbols::Resolution;
use crate::ast::{
    TypeIndex,
    symbols::{EnumBool, SymbolTable},
};
use crate::parser::out::Span;
use mlc_type::CompileType::List;
use std::collections::HashMap;

pub type ListType = mlc_type::ListType<super::CompilerTypes>;
impl super::InstantiateType for ListType {
    fn generic_instance_name(
        &self,
        arena: &(impl crate::ast::types::TypeLookup + ?Sized),
        params: &HashMap<GenericIndex, TypeIndex>,
    ) -> String {
        SymbolName::array(
            &self.element_type.generic_instance_name(arena, params),
            self.length,
        )
    }

    fn instantiation(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        symbols: &mut dyn Resolution,
        actives: Option<&crate::ast::function::InstantiationActives>,
        span: Span,
    ) -> Option<TypeIndex> {
        let child = self
            .element_type
            .instantiation(config, params, symbols, actives, span)?;
        let instance = ListType::new(child, self.length);

        let name = instance.format(symbols);
        let ident = get_ident(&name);

        Some(symbols.insert_type(ident, List(instance)))
    }
}
