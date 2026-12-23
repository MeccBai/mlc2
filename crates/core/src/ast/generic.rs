//! Type parameter identities, projections and substitution for concrete instances.
use crate::ast::{
    TypeIndex,
    arena::{ArenaIndex, FuncArena, GenericArena, GenericIndex, InterfaceArena, NamedArena},
    config,
    config::Config,
    function,
    symbols::Resolution,
    types::{CompileType, UnitType},
};
use crate::diagnostic::error::{CompileError, IllegalUseError, ResolveError};
use crate::parser::out::Span;
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenericParameter {
    pub(crate) bound: Option<super::constraints::Bound>,
    pub(crate) projection: Option<super::types::callable::Projection>,
    pub(crate) type_pack: bool,
    pub name: String,
}

impl GenericParameter {
    pub fn empty(name: String) -> Self {
        Self {
            bound: None,
            name,
            projection: None,
            type_pack: false,
        }
    }
}

pub type UnitArena = NamedArena<UnitType>;
pub type UnitIndex = ArenaIndex<UnitType>;

#[derive(Debug, Clone, PartialEq)]
pub struct GenericTable {
    pub parameters: GenericArena,
    pub units: UnitArena,
    pub functions: FuncArena,
    pub interfaces: InterfaceArena,
}

impl GenericTable {
    pub fn new() -> Self {
        Self::for_file(config::FileId::new(1))
    }

    pub fn for_file(file_id: config::FileId) -> Self {
        Self {
            parameters: GenericArena::for_file(file_id),
            units: UnitArena::for_file(file_id),
            functions: FuncArena::for_file(file_id),
            interfaces: InterfaceArena::for_file(file_id),
        }
    }
}

impl GenericIndex {
    /// Validate the shape even for parameters not referenced by the template body.
    pub(crate) fn check_argument(
        self,
        argument: TypeIndex,
        config: &mut Config,
        symbols: &dyn Resolution,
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

    pub fn instantiation(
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

impl TypeIndex {
    pub fn instantiation(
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
