//! Concrete type identities and operations shared by compiler passes.
use crate::{CompileType, CompileType::Ref, GenericIndex, TypeIndex, unit::UnitType};
use mlc_diagnostic::ice::ice;
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CompilerTypes;

impl crate::Model for CompilerTypes {
    type TypeIndex = TypeIndex;
    type FuncIndex = crate::FuncIndex;
    type ConstantData = crate::constant::ConstantData;
    type Contract = crate::contract::Contract;
    type UnitType = UnitType;
    type GenericIndex = GenericIndex;
    type UnitIndex = crate::UnitIndex;
    fn unit(unit: &UnitType) -> crate::UnitView<'_, Self> {
        crate::UnitView {
            name: &unit.name,
            members: &unit.members,
            variant: unit.variant.as_ref(),
            generic: unit.has_generic(),
            needs_drop: unit.deconstruct.is_some(),
            resource_policy: unit.resource.is_some(),
            no_send: unit
                .resource
                .as_ref()
                .is_some_and(|p| p.declaration.no_send),
            atomic: unit
                .attributes
                .contains(&crate::attribute::UnitAttribute::Atomic),
        }
    }
    fn generic_name(index: GenericIndex) -> String {
        format!("\0generic:{index:?}")
    }
    fn is_empty(index: TypeIndex) -> bool {
        index.is_empty()
    }
    fn same_unit(
        a: &UnitType,
        b: &UnitType,
        same_index: bool,
        tolerance: bool,
        same_argument: impl Fn(TypeIndex, TypeIndex) -> bool,
    ) -> bool {
        if a.dispatch.is_some() || b.dispatch.is_some() {
            return match (&a.dispatch, &b.dispatch) {
                (Some(a), Some(b)) => a.accepts(b) && (tolerance || b.accepts(a)),
                _ => false,
            };
        }
        match (&a.application, &b.application) {
            (Some(a), Some(b)) => {
                a.same_template(b)
                    && a.concrete == b.concrete
                    && a.const_keys == b.const_keys
                    && a.arguments.len() == b.arguments.len()
                    && a.arguments
                        .iter()
                        .zip(&b.arguments)
                        .all(|(x, y)| same_argument(*x, *y))
            }
            (None, None) if a.is_tuple() && b.is_tuple() => a.name == b.name,
            _ => same_index,
        }
    }
    fn generic_layout() -> ! {
        ice("Cannot get layout of a Generic type.")
    }
}
impl TypeIndex {
    pub fn is_immutable(&self, arena: &(impl crate::Lookup<CompilerTypes> + ?Sized)) -> bool {
        arena.get_type(*self).is_immutable()
    }
    pub fn with_immutability(
        self,
        immut: bool,
        arena: &mut (impl crate::Storage<CompilerTypes> + ?Sized),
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
        arena.insert_type(name, qualified)
    }
    pub fn deref(
        &self,
        arena: &mut (impl crate::Storage<CompilerTypes> + ?Sized),
    ) -> Option<TypeIndex> {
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
}

use crate::{
    CompileType::{Base, Enum, Generic, List, Unit},
    RefType, base_type,
};
impl TypeIndex {
    pub fn dump(&self, arena: &(impl crate::Lookup<CompilerTypes> + ?Sized)) -> String {
        arena.get_type(*self).dump(arena)
    }
    pub fn format(&self, arena: &(impl crate::Lookup<CompilerTypes> + ?Sized)) -> String {
        arena.get_type(*self).format(arena)
    }
    pub fn is_generic(&self, arena: &(impl crate::Lookup<CompilerTypes> + ?Sized)) -> bool {
        let ty = arena.get_type(*self).unqualified(arena);
        ty.is_generic(arena)
    }
    pub fn has_generic(&self, arena: &(impl crate::Lookup<CompilerTypes> + ?Sized)) -> bool {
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
    pub fn is_base(&self, arena: &(impl crate::Lookup<CompilerTypes> + ?Sized)) -> bool {
        matches!(arena.get_type(*self).unqualified(arena), Base(_))
    }
    pub fn is_ref(&self, arena: &(impl crate::Lookup<CompilerTypes> + ?Sized)) -> bool {
        matches!(arena.get_type(*self).unqualified(arena), Ref(_))
    }
    pub fn is_resource(&self, arena: &(impl crate::Lookup<CompilerTypes> + ?Sized)) -> bool {
        !self.is_empty()
            && matches!(arena.get_type(*self).unqualified(arena), Ref(reference) if reference.ownership)
    }
    pub fn is_unit(&self, arena: &(impl crate::Lookup<CompilerTypes> + ?Sized)) -> bool {
        matches!(arena.get_type(*self).unqualified(arena), Unit(_))
    }
    pub fn is_async(&self, arena: &(impl crate::Lookup<CompilerTypes> + ?Sized)) -> bool {
        !self.is_empty()
            && matches!(arena.get_type(*self).unqualified(arena), Unit(u) if u.attributes.contains(&crate::attribute::UnitAttribute::Async))
    }
    pub fn is_integer(&self, arena: &(impl crate::Lookup<CompilerTypes> + ?Sized)) -> bool {
        matches!(arena.get_type(*self).unqualified(arena), Base(base) if base.data_type() == base_type::DataType::Integer)
    }
    pub fn is_float(&self, arena: &(impl crate::Lookup<CompilerTypes> + ?Sized)) -> bool {
        matches!(arena.get_type(*self).unqualified(arena), Base(base) if base.data_type() == base_type::DataType::Float)
    }
    pub fn is_signed(&self, arena: &(impl crate::Lookup<CompilerTypes> + ?Sized)) -> bool {
        matches!(arena.get_type(*self).unqualified(arena), Base(base) if base.signed())
    }
    pub fn get_generic_index(
        &self,
        arena: &(impl crate::Lookup<CompilerTypes> + ?Sized),
    ) -> GenericIndex {
        let ty = arena.get_type(*self).unqualified(arena);
        match ty {
            Generic(index) => *index,
            _ => {
                ice("TypeIndex is not a Generic type.");
            }
        }
    }
    pub fn symbol_name(&self, arena: &(impl crate::Lookup<CompilerTypes> + ?Sized)) -> String {
        if self.is_generic(arena) {
            ice("TypeIndex is a Generic type. Cannot get symbol name of a Generic type.")
        } else {
            self.format(arena)
        }
    }
    pub fn make_ref(
        &self,
        arena: &mut (impl crate::Storage<CompilerTypes> + ?Sized),
        mut_base: bool,
    ) -> TypeIndex {
        let base = self.with_immutability(false, arena);
        let ty = arena.get_type(base).unqualified(arena);
        match ty {
            Ref(ref_type) if !ref_type.ownership && ref_type.mut_base == mut_base => {
                let new_ref = RefType::new(ref_type.base, ref_type.level + 1, mut_base);
                let type_str = new_ref.format(arena);
                let ident = type_str;
                arena.insert_type(ident, Ref(new_ref))
            }
            _ => {
                let new_ref = RefType::new(base, 1, mut_base);
                let type_str = new_ref.format(arena);
                let ident = type_str;
                arena.insert_type(ident, Ref(new_ref))
            }
        }
    }
}
