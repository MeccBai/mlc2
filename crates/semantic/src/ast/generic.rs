//! Type parameter identities, projections and substitution for concrete instances.
use crate::ast::ops::*;
use crate::ast::symbols::SymbolLookup;
use crate::ast::{
    TypeIndex,
    arena::GenericIndex,
    config,
    config::Config,
    function,
    symbols::Resolution,
    types::{CompileType, UnitType},
};
use crate::diagnostic::error::{CompileError, IllegalUseError, ResolveError};
use crate::parser::out::Span;
use std::collections::HashMap;

use super::types::callable::ResolveProjection;
pub use mlc_core::{
    UnitIndex,
    generic::{GenericParameter, GenericTable, UnitArena},
};

pub trait GenericArgument: Sized {
    fn check_argument(
        self,
        argument: TypeIndex,
        config: &mut Config,
        symbols: &dyn SymbolLookup,
        span: Span,
    ) -> bool;
    fn instantiation(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        symbols: &mut dyn Resolution,
        span: Span,
    ) -> Option<TypeIndex>;
}
impl GenericArgument for GenericIndex {
    /// Validate the shape even for parameters not referenced by the template body.
    fn check_argument(
        self,
        argument: TypeIndex,
        config: &mut Config,
        symbols: &dyn SymbolLookup,
        span: Span,
    ) -> bool {
        if !argument.is_empty()
            && symbols.get_generic(self).type_pack
                == (matches!(symbols.get_type(argument), CompileType::TypePack(_))
                    || crate::ast::types::pack::parameter(argument, symbols).is_some())
        {
            return true;
        }
        config.submit_error(
            CompileError::IllegalUse(IllegalUseError::GenericCountMismatch),
            span,
        );
        false
    }

    fn instantiation(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        symbols: &mut dyn Resolution,
        span: Span,
    ) -> Option<TypeIndex> {
        if let Some(query) = symbols.get_generic(self).projection.clone() {
            return query.instantiate(config, params, symbols, span);
        }
        let Some(&param) = params.get(&self) else {
            config.submit_error(CompileError::Resolve(ResolveError::UnknownGeneric), span);
            return None;
        };
        self.check_argument(param, config, symbols, span)
            .then_some(param)
    }
}

pub trait TypeInstantiation: Sized {
    fn instantiation(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        symbols: &mut dyn Resolution,
        actives: Option<&function::InstantiationActives>,
        span: Span,
    ) -> Option<TypeIndex>;
}
impl TypeInstantiation for TypeIndex {
    fn instantiation(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        symbols: &mut dyn Resolution,
        actives: Option<&function::InstantiationActives>,
        span: Span,
    ) -> Option<TypeIndex> {
        mlc_syntax::stack::instantiation(config.current_file());
        if config.is_poisoned() {
            return None;
        }
        let value = self.is_immutable(symbols);
        let ty = symbols.get_type(self).unqualified(symbols).clone();
        match ty {
            CompileType::TypePack(_) => Some(self),
            CompileType::MacroType(_) => panic!("Macro metadata reached runtime generic matching"),
            CompileType::Str | CompileType::Base(_) | CompileType::Enum(_) => Some(self),
            CompileType::Function(function) if !function.is_generic(symbols) => Some(self),
            CompileType::Function(function) => function
                .instantiation(config, params, symbols, actives, span)
                .map(|index| index.with_immutability(value, symbols)),
            CompileType::Generic(generic) => generic
                .instantiation(config, params, symbols, span)
                .map(|index| index.with_immutability(value, symbols)),
            CompileType::Unit(unit) if !unit.has_generic() => Some(self),
            CompileType::Unit(unit) => unit
                .instantiation(config, params, symbols, actives, span)
                .map(|index| index.with_immutability(value, symbols)),
            CompileType::List(list) => list
                .instantiation(config, params, symbols, actives, span)
                .map(|index| index.with_immutability(value, symbols)),
            CompileType::Ref(ref_type) => ref_type
                .instantiation(config, params, symbols, actives, span)
                .map(|index| index.with_immutability(value, symbols)),
            CompileType::Qualified { .. } => unreachable!(),
        }
    }
}

#[cfg(test)]
mod tests;

use crate::ast::types::InstantiateType;
