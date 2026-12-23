use crate::ast::ops::*;
use mlc_type::CompileType::{Base, Enum, Generic, List, Ref, Unit};
use mlc_type::Storage;
pub(crate) mod callable;
pub(crate) mod pack;
use std::collections::HashMap;
pub mod base_type;
pub use base_type::BaseType;

pub mod ref_type;
pub use ref_type::RefType;

pub mod unit_type;
pub use unit_type::UnitType;

pub mod list_type;
pub use list_type::ListType;
pub mod enum_type;

pub use enum_type::{EnumBinding, EnumType};
pub mod function_type;
pub mod union_type;
pub use function_type::{FunctionBinding, FunctionType};
pub use union_type::UnionType;

pub mod layout;
pub use layout::{FieldLayout, Layout, PairLayout, UnionLayout};
mod lookup;
mod resolve;
pub(crate) mod visibility;
pub use lookup::{TypeLookup, TypeStorage};
pub use resolve::{TypeContext, resolve_type, resolve_type_with_bindings};

use crate::ast::{
    GenericIndex, TypeArena, TypeIndex,
    arena::get_ident,
    config::Config,
    symbol_name::SymbolName,
    symbols::{EnumBool, SymbolTable},
};
use crate::diagnostic::{
    error::{CompileError, ResolveError},
    ice::ice,
};
use crate::parser::out::{Spanned, TempType};

pub use mlc_syntax::ValueType;
pub use mlc_type::MacroType;
pub trait InstantiateType: Sized {
    fn generic_instance_name(
        &self,
        arena: &(impl TypeLookup + ?Sized),
        params: &HashMap<GenericIndex, TypeIndex>,
    ) -> String;
    fn instantiation(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        symbols: &mut dyn crate::ast::symbols::Resolution,
        actives: Option<&crate::ast::function::InstantiationActives>,
        span: crate::parser::out::Span,
    ) -> Option<TypeIndex>;
}
pub use mlc_core::CompilerTypes;
pub type CompileType = mlc_core::CompileType<CompilerTypes>;

impl TypeArena {
    pub fn new() -> (Self, HashMap<usize, TypeIndex>) {
        Self::new_for_file(crate::ast::config::FileId::new(1))
    }

    pub fn new_for_file(file_id: crate::ast::config::FileId) -> (Self, HashMap<usize, TypeIndex>) {
        Self::initialize(Self::for_file(file_id))
    }

    pub(crate) fn initialize(mut arena: Self) -> (Self, HashMap<usize, TypeIndex>) {
        let mut view = HashMap::<usize, TypeIndex>::new();
        for (index, ty) in BaseType::base_types() {
            let name = ty.name();
            let ty_index = arena.insert_type(name, Base(ty));
            view.insert(index, ty_index);
        }
        arena.insert_type(get_ident(&"str".to_owned()), CompileType::Str);
        (arena, view)
    }
}

pub trait GenericName: Sized {
    fn generic_instance_name(
        &self,
        arena: &(impl crate::ast::types::TypeLookup + ?Sized),
        params: &HashMap<GenericIndex, TypeIndex>,
    ) -> String;
}
impl GenericName for TypeIndex {
    fn generic_instance_name(
        &self,
        arena: &(impl crate::ast::types::TypeLookup + ?Sized),
        params: &HashMap<GenericIndex, TypeIndex>,
    ) -> String {
        if self.has_generic(arena) {
            let ty = arena.get_type(*self).unqualified(arena);
            match ty {
                Ref(ref_type) => ref_type.generic_instance_name(arena, params),
                Unit(unit) => unit.generic_instance_name(arena, params),
                List(list) => list.generic_instance_name(arena, params),
                CompileType::Function(function) => function.generic_instance_name(arena, params),
                _ => ice(
                    "TypeIndex is not a Generic type. Cannot get generic instance name of a non-generic type.",
                ),
            }
        } else {
            if self.is_generic(arena) {
                let ty = params.get(&self.get_generic_index(arena));
                if let Some(ty) = ty {
                    ty.format(arena)
                } else {
                    ice(
                        "TypeIndex is not a Generic type. Cannot get generic instance name of a non-generic type.",
                    )
                }
            } else {
                self.format(arena)
            }
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod layout_tests;

/// Atomic storage embedded by value. References point to separate storage.
pub fn contains_atomic(ty: TypeIndex, symbols: &dyn TypeLookup) -> bool {
    mlc_type::contains_atomic::<CompilerTypes>(ty, symbols)
}
