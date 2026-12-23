//! Type checks and target layout for concrete compiler indices.
use crate::{
    CompilerTypes, FieldLayout, Layout, Model, TypeIndex, TypeLayout, UnitLayout, unit::UnitType,
};
pub trait TypeOps: Sized {
    fn unqualified_index(self, arena: &(impl crate::Lookup<CompilerTypes> + ?Sized)) -> Self;
    fn size(&self, arena: &(impl crate::Lookup<CompilerTypes> + ?Sized)) -> usize;
    fn align(&self, arena: &(impl crate::Lookup<CompilerTypes> + ?Sized)) -> usize;
    fn has_res(&self, arena: &(impl crate::Lookup<CompilerTypes> + ?Sized)) -> bool;
    fn non_send_resource(
        self,
        arena: &(impl crate::Lookup<CompilerTypes> + ?Sized),
    ) -> Option<String>;
    fn type_check(
        &self,
        tolerance: bool,
        other: &TypeIndex,
        arena: &(impl crate::Lookup<CompilerTypes> + ?Sized),
    ) -> bool;
    fn same_argument(
        self,
        other: Self,
        arena: &(impl crate::Lookup<CompilerTypes> + ?Sized),
    ) -> bool;
}
impl TypeOps for TypeIndex {
    fn unqualified_index(self, arena: &(impl crate::Lookup<CompilerTypes> + ?Sized)) -> Self {
        crate::unqualified_index::<CompilerTypes>(self, arena)
    }
    fn size(&self, arena: &(impl crate::Lookup<CompilerTypes> + ?Sized)) -> usize {
        self.layout(arena).size
    }
    fn align(&self, arena: &(impl crate::Lookup<CompilerTypes> + ?Sized)) -> usize {
        self.layout(arena).align
    }
    fn has_res(&self, arena: &(impl crate::Lookup<CompilerTypes> + ?Sized)) -> bool {
        crate::has_res::<CompilerTypes>(*self, arena)
    }
    fn non_send_resource(
        self,
        arena: &(impl crate::Lookup<CompilerTypes> + ?Sized),
    ) -> Option<String> {
        crate::non_send_resource::<CompilerTypes>(self, arena)
    }
    fn type_check(
        &self,
        tolerance: bool,
        other: &TypeIndex,
        arena: &(impl crate::Lookup<CompilerTypes> + ?Sized),
    ) -> bool {
        crate::type_check::<CompilerTypes>(*self, tolerance, *other, arena)
    }
    fn same_argument(
        self,
        other: Self,
        arena: &(impl crate::Lookup<CompilerTypes> + ?Sized),
    ) -> bool {
        crate::same_argument::<CompilerTypes>(self, other, arena)
    }
}
pub trait TypeGeometry: Sized {
    fn layout(&self, types: &(impl crate::Lookup<CompilerTypes> + ?Sized)) -> Layout;
}
impl TypeGeometry for TypeIndex {
    fn layout(&self, types: &(impl crate::Lookup<CompilerTypes> + ?Sized)) -> Layout {
        types.get_type(*self).layout(types)
    }
}

pub trait UnitGeometry: Sized {
    fn field_layouts<'a>(
        &'a self,
        types: &'a (impl crate::Lookup<CompilerTypes> + ?Sized),
    ) -> impl Iterator<Item = FieldLayout> + 'a;
    fn layout(&self, types: &(impl crate::Lookup<CompilerTypes> + ?Sized)) -> Layout;
}

impl UnitGeometry for UnitType {
    fn field_layouts<'a>(
        &'a self,
        types: &'a (impl crate::Lookup<CompilerTypes> + ?Sized),
    ) -> impl Iterator<Item = FieldLayout> + 'a {
        CompilerTypes::unit(self).field_layouts(types)
    }

    fn layout(&self, types: &(impl crate::Lookup<CompilerTypes> + ?Sized)) -> Layout {
        CompilerTypes::unit(self).layout(types)
    }
}
