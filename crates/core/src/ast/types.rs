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

pub use enum_type::EnumType;
pub mod function_type;
pub mod union_type;
pub use function_type::FunctionType;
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
    types::CompileType::{Base, Enum, Generic, List, Ref, Unit},
};
use crate::diagnostic::{
    error::{CompileError, ResolveError},
    ice::ice,
};
use crate::parser::out::{Spanned, TempType};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MacroType {
    Pack(String),
    Args(Option<String>),
    Arg(Option<String>),
    Name,
    Type,
    Generic,
    Names,
    Types,
    Values,
    Value,
}

impl MacroType {
    pub fn from_path(path: &[String], requirement: Option<String>) -> Option<Self> {
        let [std, module, name] = path else {
            return None;
        };
        if std != "std" || module != "meta" {
            return None;
        }
        match name.as_str() {
            "Pack" => requirement.map(Self::Pack),
            "Args" => Some(Self::Args(requirement)),
            "Arg" => Some(Self::Arg(requirement)),
            "Name" if requirement.is_none() => Some(Self::Name),
            "Type" if requirement.is_none() => Some(Self::Type),
            "Generic" if requirement.is_none() => Some(Self::Generic),
            "Names" if requirement.is_none() => Some(Self::Names),
            "Types" if requirement.is_none() => Some(Self::Types),
            "Values" | "Options" if requirement.is_none() => Some(Self::Values),
            "Value" if requirement.is_none() => Some(Self::Value),
            _ => None,
        }
    }
}

impl std::fmt::Display for MacroType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (name, requirement) = match self {
            Self::Pack(element) => ("Pack", Some(element.as_str())),
            Self::Args(requirement) => ("Args", requirement.as_deref()),
            Self::Arg(requirement) => ("Arg", requirement.as_deref()),
            Self::Name => ("Name", None),
            Self::Type => ("Type", None),
            Self::Generic => ("Generic", None),
            Self::Names => ("Names", None),
            Self::Types => ("Types", None),
            Self::Values => ("Values", None),
            Self::Value => ("Value", None),
        };
        write!(f, "std::meta::{name}")?;
        if let Some(requirement) = requirement {
            write!(f, "<{requirement}>")?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompileType {
    MacroType(MacroType),
    /// Compile-time binding for a trailing std::meta::Types parameter.
    TypePack(Vec<TypeIndex>),
    /// Native UTF-8 view. Writable backing requires the explicit mut str qualification.
    Str,
    Function(FunctionType),
    Base(BaseType),
    Ref(RefType),
    Unit(UnitType),
    List(ListType),
    Enum(EnumType),
    Generic(GenericIndex),
    /// Write protection only; compile-time availability belongs to values and bindings.
    Qualified {
        base: TypeIndex,
        immut: bool,
    },
}

pub use mlc_syntax::ValueType;

impl CompileType {
    pub fn is_immutable(&self) -> bool {
        match self {
            Self::Qualified { immut, .. } => *immut,
            _ => false,
        }
    }

    pub(crate) fn mutable_str(arena: &mut (impl TypeStorage + ?Sized)) -> TypeIndex {
        let base = arena.insert_type("str".into(), Self::Str);
        arena.insert_type("mut str".to_owned(), Self::Qualified { base, immut: false })
    }

    pub fn is_mutable_str(&self, arena: &(impl TypeLookup + ?Sized)) -> bool {
        match self {
            Self::Qualified { base, immut: false }
                if matches!(arena.get_type(*base), Self::Str) =>
            {
                true
            }
            Self::Qualified { base, .. } => arena.get_type(*base).is_mutable_str(arena),
            _ => false,
        }
    }

    pub(crate) fn without_immutability<'a>(
        &'a self,
        arena: &'a (impl TypeLookup + ?Sized),
    ) -> &'a Self {
        match self {
            Self::Qualified { base, immut: true } => arena.get_type(*base),
            ty => ty,
        }
    }

    pub fn unqualified<'a>(&'a self, arena: &'a (impl TypeLookup + ?Sized)) -> &'a Self {
        match self {
            Self::Qualified { base, .. } => arena.get_type(*base).unqualified(arena),
            _ => self,
        }
    }

    pub fn is_generic(&self, arena: &(impl crate::ast::types::TypeLookup + ?Sized)) -> bool {
        match self {
            Self::Qualified { base, .. } => base.is_generic(arena),
            Generic(_) => true,
            CompileType::TypePack(_)
            | CompileType::MacroType(_)
            | CompileType::Str
            | Base(_)
            | Enum(_) => false,
            Self::Function(function) => function.is_generic(arena),
            Ref(ref_type) => ref_type.base.is_generic(arena),
            Unit(unit_type) => unit_type.has_generic(),
            List(list_type) => list_type.is_generic(arena),
        }
    }

    pub fn format(&self, arena: &(impl crate::ast::types::TypeLookup + ?Sized)) -> String {
        match self {
            Self::Str => "str".into(),
            Self::MacroType(ty) => ty.to_string(),
            Self::TypePack(items) => pack::format(items, arena),
            Self::Function(function) => function.format(arena),
            Self::Qualified { base, immut } => {
                format!(
                    "{}{}",
                    if *immut {
                        "val "
                    } else if matches!(arena.get_type(*base), Self::Str) {
                        "mut "
                    } else {
                        ""
                    },
                    base.format(arena)
                )
            }
            Base(base_type) => base_type.name(),
            Ref(ref_type) => ref_type.format(arena),
            Unit(unit_type) => unit_type.format(),
            List(list_type) => list_type.format(arena),
            Enum(enum_type) => enum_type.name.clone(),
            Generic(index) => SymbolName::generic_type(*index),
        }
    }

    pub fn dump(&self, arena: &(impl crate::ast::types::TypeLookup + ?Sized)) -> String {
        match self {
            Self::Str => "str".into(),
            Self::MacroType(ty) => ty.to_string(),
            Self::TypePack(items) => pack::format(items, arena),
            Self::Function(function) => function.format(arena),
            Self::Qualified { base, immut } => {
                format!(
                    "{}{}",
                    if *immut {
                        "val "
                    } else if matches!(arena.get_type(*base), Self::Str) {
                        "mut "
                    } else {
                        ""
                    },
                    base.dump(arena)
                )
            }
            Base(base) => base.dump(),
            Ref(reference) => reference.dump(arena),
            Unit(unit) => unit.dump(arena),
            List(list) => list.dump(arena),
            Enum(enm) => enm.dump(),
            Generic(index) => SymbolName::generic_type(*index),
        }
    }

    pub fn size(&self, arena: &(impl crate::ast::types::TypeLookup + ?Sized)) -> usize {
        self.layout(arena).size
    }
}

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
            let name = match &ty {
                Base(base) => get_ident(&base.name()),
                _ => ice("New type arena cannot contain other types."),
            };
            let ty_index = arena.insert_type(name, ty);
            view.insert(index, ty_index);
        }
        arena.insert_type(get_ident(&"str".to_owned()), CompileType::Str);
        (arena, view)
    }
}

impl TypeIndex {
    pub(crate) fn unqualified_index(mut self, arena: &(impl TypeLookup + ?Sized)) -> Self {
        while let CompileType::Qualified { base, .. } = arena.get_type(self) {
            self = *base;
        }
        self
    }

    pub fn is_immutable(&self, arena: &(impl crate::ast::types::TypeLookup + ?Sized)) -> bool {
        arena.get_type(*self).is_immutable()
    }

    pub fn with_immutability(
        self,
        immut: bool,
        arena: &mut (impl crate::ast::types::TypeStorage + ?Sized),
    ) -> Self {
        if self.is_empty() || self.is_immutable(arena) == immut {
            return self;
        }
        if !immut {
            let CompileType::Qualified { base, .. } = arena.get_type(self) else {
                unreachable!()
            };
            return *base;
        }
        let qualified = CompileType::Qualified { base: self, immut };
        let name = qualified.format(arena);
        arena.insert_type(get_ident(&name), qualified)
    }
    pub fn size(&self, arena: &(impl crate::ast::types::TypeLookup + ?Sized)) -> usize {
        self.layout(arena).size
    }

    pub fn align(&self, arena: &(impl crate::ast::types::TypeLookup + ?Sized)) -> usize {
        self.layout(arena).align
    }

    pub fn dump(&self, arena: &(impl crate::ast::types::TypeLookup + ?Sized)) -> String {
        let ty = arena.get_type(*self);
        if let CompileType::Qualified { .. } = ty {
            return ty.dump(arena);
        }
        match ty {
            CompileType::Str => "str".into(),
            CompileType::MacroType(ty) => ty.to_string(),
            CompileType::TypePack(items) => pack::format(items, arena),
            CompileType::Function(function) => function.format(arena),
            Base(base) => base.dump(),
            Ref(ref_type) => ref_type.dump(arena),
            Unit(unit) => unit.dump(arena),
            List(list) => list.dump(arena),
            Enum(enm) => enm.dump(),
            Generic(index) => SymbolName::generic_type(*index),
            CompileType::Qualified { .. } => unreachable!(),
        }
    }

    pub fn format(&self, arena: &(impl crate::ast::types::TypeLookup + ?Sized)) -> String {
        let ty = arena.get_type(*self);
        if let CompileType::Qualified { .. } = ty {
            return ty.format(arena);
        }
        match ty {
            CompileType::Str => "str".into(),
            CompileType::MacroType(ty) => ty.to_string(),
            CompileType::TypePack(items) => pack::format(items, arena),
            CompileType::Function(function) => function.format(arena),
            Base(base_type) => base_type.name(),
            Ref(ref_type) => ref_type.format(arena),
            Unit(unit) => unit.format(),
            List(list) => list.format(arena),
            Enum(enum_type) => enum_type.name.clone(),
            Generic(index) => SymbolName::generic_type(*index),
            CompileType::Qualified { .. } => unreachable!(),
        }
    }

    pub fn is_generic(&self, arena: &(impl crate::ast::types::TypeLookup + ?Sized)) -> bool {
        let ty = arena.get_type(*self).unqualified(arena);
        ty.is_generic(arena)
    }

    pub fn has_generic(&self, arena: &(impl crate::ast::types::TypeLookup + ?Sized)) -> bool {
        let ty = arena.get_type(*self).unqualified(arena);
        match ty {
            CompileType::TypePack(_)
            | CompileType::MacroType(_)
            | CompileType::Str
            | Base(_)
            | Enum(_) => false,
            CompileType::Function(function) => function.is_generic(arena),
            Ref(ref_type) => ref_type.base.has_generic(arena),
            Unit(unit) => unit.has_generic(),
            List(list) => list.is_generic(arena),
            Generic(_) => false,
            CompileType::Qualified { .. } => unreachable!(),
        }
    }

    pub fn is_base(&self, arena: &(impl crate::ast::types::TypeLookup + ?Sized)) -> bool {
        matches!(arena.get_type(*self).unqualified(arena), Base(_))
    }

    pub fn is_ref(&self, arena: &(impl crate::ast::types::TypeLookup + ?Sized)) -> bool {
        matches!(arena.get_type(*self).unqualified(arena), Ref(_))
    }

    pub fn is_resource(&self, arena: &(impl TypeLookup + ?Sized)) -> bool {
        !self.is_empty()
            && matches!(arena.get_type(*self).unqualified(arena), Ref(reference) if reference.ownership)
    }

    /// 普通引用不会传播所有权，聚合类型由内部析构体标记。
    pub fn has_res(&self, arena: &(impl TypeLookup + ?Sized)) -> bool {
        if self.is_empty() {
            return false;
        }
        match arena.get_type(*self).unqualified(arena) {
            Ref(reference) => reference.ownership,
            Unit(unit) => unit.deconstruct.is_some(),
            List(list) => list.element_type.has_res(arena),
            _ => false,
        }
    }

    /// Shared by async transfer diagnostics and the generic_is_send constraint.
    pub(crate) fn non_send_resource(self, arena: &(impl TypeLookup + ?Sized)) -> Option<String> {
        let mut pending = vec![self];
        let mut seen = std::collections::HashSet::new();
        while let Some(ty) = pending.pop() {
            if ty.is_empty() || !seen.insert(ty) {
                continue;
            }
            match arena.get_type(ty).unqualified(arena) {
                Ref(r) => pending.push(r.base),
                List(l) => pending.push(l.element_type),
                Unit(u) => {
                    if u.resource.as_ref().is_some_and(|p| p.declaration.no_send) {
                        return Some(u.format());
                    }
                    pending.extend(u.members.iter().map(|m| m.member_type));
                }
                _ => {}
            }
        }
        None
    }

    pub fn is_unit(&self, arena: &(impl crate::ast::types::TypeLookup + ?Sized)) -> bool {
        matches!(arena.get_type(*self).unqualified(arena), Unit(_))
    }

    pub fn is_async(&self, arena: &(impl crate::ast::types::TypeLookup + ?Sized)) -> bool {
        !self.is_empty()
            && matches!(arena.get_type(*self).unqualified(arena), Unit(u) if u.attributes.contains(&crate::ast::attribute::UnitAttribute::Async))
    }

    pub fn is_integer(&self, arena: &(impl crate::ast::types::TypeLookup + ?Sized)) -> bool {
        matches!(arena.get_type(*self).unqualified(arena), Base(base) if base.data_type() == base_type::DataType::Integer)
    }

    pub fn is_float(&self, arena: &(impl crate::ast::types::TypeLookup + ?Sized)) -> bool {
        matches!(arena.get_type(*self).unqualified(arena), Base(base) if base.data_type() == base_type::DataType::Float)
    }

    pub fn is_signed(&self, arena: &(impl crate::ast::types::TypeLookup + ?Sized)) -> bool {
        matches!(arena.get_type(*self).unqualified(arena), Base(base) if base.signed())
    }

    pub fn get_generic_index(
        &self,
        arena: &(impl crate::ast::types::TypeLookup + ?Sized),
    ) -> GenericIndex {
        let ty = arena.get_type(*self).unqualified(arena);
        match ty {
            Generic(index) => *index,
            _ => {
                ice("TypeIndex is not a Generic type.");
            }
        }
    }

    pub fn symbol_name(&self, arena: &(impl crate::ast::types::TypeLookup + ?Sized)) -> String {
        if self.is_generic(arena) {
            ice("TypeIndex is a Generic type. Cannot get symbol name of a Generic type.")
        } else {
            self.format(arena)
        }
    }

    pub fn generic_instance_name(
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

    pub fn deref(&self, arena: &mut (impl TypeStorage + ?Sized)) -> Option<TypeIndex> {
        let ty = arena.get_type(*self).unqualified(arena);
        match ty {
            Ref(ref_type) => {
                let mutable = ref_type.mut_base;
                ref_type.clone().deref(arena).map(|base| {
                    let value = !mutable;
                    base.with_immutability(value, arena)
                })
            }
            _ => ice("Non-ref type cannot be de referenced."),
        }
    }

    pub fn make_ref(
        &self,
        arena: &mut (impl crate::ast::types::TypeStorage + ?Sized),
        mut_base: bool,
    ) -> TypeIndex {
        let base = self.with_immutability(false, arena);
        let ty = arena.get_type(base).unqualified(arena);
        match ty {
            Ref(ref_type) if !ref_type.ownership && ref_type.mut_base == mut_base => {
                let new_ref = RefType::new(ref_type.base, ref_type.level + 1, mut_base);
                let type_str = new_ref.format(arena);
                let ident = get_ident(&type_str);
                arena.insert_type(ident, Ref(new_ref))
            }
            _ => {
                let new_ref = RefType::new(base, 1, mut_base);
                let type_str = new_ref.format(arena);
                let ident = get_ident(&type_str);
                arena.insert_type(ident, Ref(new_ref))
            }
        }
    }

    pub fn type_check(
        &self,
        tolerance: bool,
        other: &TypeIndex,
        arena: &(impl crate::ast::types::TypeLookup + ?Sized),
    ) -> bool {
        if self == other {
            return true;
        }

        if arena.get_type(*self).is_mutable_str(arena)
            && !arena.get_type(*other).is_mutable_str(arena)
        {
            return false;
        }
        let target = self.unqualified_index(arena);
        let other = other.unqualified_index(arena);
        match (arena.get_type(target), arena.get_type(other)) {
            (CompileType::Str, CompileType::Str) => true,
            (CompileType::MacroType(a), CompileType::MacroType(b)) => a == b,
            (CompileType::Function(a), CompileType::Function(b)) => a.accepts(b, arena),
            (Base(base), Base(other)) => base.type_check(tolerance, other),
            (Ref(ref_t), Ref(ref2)) => ref_t.type_check(ref2, arena),
            (List(list), List(list2)) => list.type_check(list2, arena),
            (Unit(a), Unit(b)) if a.dispatch.is_some() || b.dispatch.is_some() => {
                match (&a.dispatch, &b.dispatch) {
                    (Some(a), Some(b)) => a.accepts(b) && (tolerance || b.accepts(a)),
                    _ => false,
                }
            }
            (Unit(a), Unit(b)) => match (&a.application, &b.application) {
                (Some(a), Some(b)) => {
                    a.same_template(b)
                        && a.concrete == b.concrete
                        && a.const_keys == b.const_keys
                        && a.arguments.len() == b.arguments.len()
                        && a.arguments
                            .iter()
                            .zip(&b.arguments)
                            .all(|(x, y)| x.same_argument(*y, arena))
                }
                (None, None) if a.is_tuple() && b.is_tuple() => a.name == b.name,
                _ => target == other,
            },
            (Enum(_), Enum(_)) => target == other,
            (Generic(index), Generic(other)) => index == other,
            _ => false,
        }
    }

    // Tuple templates and function signatures may be interned in different
    // files. Compare their identity recursively, without assignment coercions.
    pub(crate) fn same_argument(self, other: Self, arena: &(impl TypeLookup + ?Sized)) -> bool {
        use CompileType::{Function, Qualified};
        if self == other {
            return true;
        }
        match (arena.get_type(self), arena.get_type(other)) {
            (Qualified { base: a, immut: x }, Qualified { base: b, immut: y }) => {
                x == y && a.same_argument(*b, arena)
            }
            (Function(a), Function(b)) => a == b,
            (Ref(a), Ref(b)) => {
                a.mut_base == b.mut_base
                    && a.level == b.level
                    && a.ownership == b.ownership
                    && a.base.same_argument(b.base, arena)
            }
            (List(a), List(b)) => {
                a.length == b.length && a.element_type.same_argument(b.element_type, arena)
            }
            (Unit(_), Unit(_)) => self.type_check(false, &other, arena),
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod layout_tests;

/// Atomic storage embedded by value. References point to separate storage.
pub fn contains_atomic(ty: TypeIndex, symbols: &dyn TypeLookup) -> bool {
    use crate::ast::attribute::UnitAttribute;
    if ty.is_empty() {
        return false;
    }
    match symbols.get_type(ty).unqualified(symbols) {
        CompileType::Unit(u) => {
            u.attributes.contains(&UnitAttribute::Atomic)
                || u.variant.as_ref().map_or_else(
                    || {
                        u.members
                            .iter()
                            .any(|m| contains_atomic(m.member_type, symbols))
                    },
                    |union| {
                        union
                            .candidates
                            .iter()
                            .any(|ty| contains_atomic(*ty, symbols))
                    },
                )
        }
        CompileType::List(l) => contains_atomic(l.element_type, symbols),
        _ => false,
    }
}
