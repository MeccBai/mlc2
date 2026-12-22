use crate::ast::arena::{GenericIndex, Ident, TypeArena, TypeIndex, get_ident};
use crate::ast::config::Config;
use crate::ast::symbol_name::SymbolName;
use crate::ast::symbols::Resolution;
use crate::ast::{function, types};
use crate::ast::{
    symbols::{EnumBool, SymbolTable},
    types::CompileType::{self, Ref},
};
use crate::parser::out::Span;
use std::collections::HashMap;

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub struct RefType {
    pub base: TypeIndex,
    pub mut_base: bool,
    pub level: usize,
    /// Owns the allocation; ordinary references never carry destruction responsibility.
    pub ownership: bool,
}

#[cfg(test)]
mod tests;

impl RefType {
    pub fn new(base: TypeIndex, level: usize, mut_base: bool) -> Self {
        Self {
            base,
            level,
            mut_base,
            ownership: false,
        }
    }

    pub fn owned(mut self) -> Self {
        self.ownership = true;
        self
    }

    pub fn borrowed(mut self, mutable: bool) -> Self {
        self.ownership = false;
        self.mut_base &= mutable;
        self
    }

    pub fn format(&self, arena: &(impl types::TypeLookup + ?Sized)) -> String {
        self.decorate(SymbolName::reference(
            &self.base.format(arena),
            self.level,
            self.mut_base,
        ))
    }

    fn decorate(&self, name: String) -> String {
        if self.ownership {
            SymbolName::resource(&name)
        } else {
            name
        }
    }

    pub fn deref(mut self, arena: &mut (impl types::TypeStorage + ?Sized)) -> Option<TypeIndex> {
        if self.level > 1 {
            self = self.deref_reference()?;
            let type_str = self.format(arena);
            let ident: Ident = get_ident(&type_str);
            Some(arena.insert_type(ident, Ref(self)))
        } else if self.level == 1 {
            Some(self.base)
        } else {
            None
        }
    }

    /// The remaining reference after one dereference, without interning a type.
    pub fn deref_reference(&self) -> Option<Self> {
        (self.level > 1).then(|| Self::new(self.base, self.level - 1, self.mut_base))
    }

    pub fn dump(&self, arena: &(impl types::TypeLookup + ?Sized)) -> String {
        self.format(arena)
    }

    pub fn generic_instance_name(
        &self,
        arena: &(impl types::TypeLookup + ?Sized),
        params: &HashMap<GenericIndex, TypeIndex>,
    ) -> String {
        if let types::CompileType::Generic(id) = arena.get_type(self.base).unqualified(arena)
            && let Some(&child) = params.get(id)
        {
            return self.substitute_base(child, arena).format(arena);
        }
        self.decorate(SymbolName::reference(
            &self.base.generic_instance_name(arena, params),
            self.level,
            self.mut_base,
        ))
    }

    // Match make_ref when substitution turns $T into a reference to a
    // reference. Different access modes must keep distinct layers.
    fn substitute_base(&self, child: TypeIndex, arena: &(impl types::TypeLookup + ?Sized)) -> Self {
        let mut result = Self {
            base: child,
            ..*self
        };
        if !self.ownership
            && let Ref(inner) = arena.get_type(child)
            && !inner.ownership
            && inner.mut_base == self.mut_base
        {
            result.base = inner.base;
            result.level += inner.level;
        }
        result
    }

    pub fn instantiation(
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

        Some(symbols.local_mut().types.insert(ident, Ref(instance)))
    }

    pub fn type_check(
        &self,
        other: &RefType,
        symbols: &(impl crate::ast::types::TypeLookup + ?Sized),
    ) -> bool {
        if self.ownership && !other.ownership {
            return false;
        }
        if !self.base.type_check(false, &other.base, symbols) {
            return false;
        }
        // A writable reference can replace its pointee, including its string view.
        if self.mut_base && !other.base.type_check(false, &self.base, symbols) {
            return false;
        }
        if self.level != other.level {
            return false;
        }
        if self.mut_base == true && other.mut_base == false {
            return false;
        }
        true
    }
}
