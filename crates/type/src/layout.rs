//! Recursive layout calculation for concrete types.
use crate::{CompileType, FieldLayout, Layout, Lookup, Model, UnionLayout, UnionType, UnitView};
use std::alloc::Layout as Record;

pub trait TypeLayout<M: Model> {
    fn layout(&self, types: &(impl Lookup<M> + ?Sized)) -> Layout;
    fn size(&self, types: &(impl Lookup<M> + ?Sized)) -> usize {
        self.layout(types).size
    }
}
impl<M: Model> TypeLayout<M> for CompileType<M> {
    fn layout(&self, types: &(impl Lookup<M> + ?Sized)) -> Layout {
        match self {
            CompileType::Qualified { base, .. } => types.get_type(*base).layout(types),
            CompileType::TypePack(_) | CompileType::MacroType(_) => {
                panic!("Macro metadata has no runtime layout")
            }
            CompileType::Generic(_) => M::generic_layout(),
            CompileType::Str => types.target_layout().str_layout().into(),
            CompileType::Function(_) => types.target_layout().pointer_layout(),
            CompileType::Base(base) => Layout::scalar(base.size()),
            CompileType::Unit(unit) => M::unit(unit).layout(types),
            CompileType::Ref(reference) if reference.ownership => {
                types.target_layout().resource_layout().into()
            }
            CompileType::Ref(_) => types.target_layout().pointer_layout(),
            CompileType::Enum(enm) => types.get_type(enm.underlying).layout(types),
            CompileType::List(list) => {
                let (ty, len) = (list.element_type, list.length);
                let element = types.get_type(ty).layout(types);
                Layout {
                    size: element
                        .stride()
                        .checked_mul(len)
                        .expect("array layout overflow"),
                    align: element.align,
                }
            }
        }
    }
}
pub trait VariantLayout<M: Model> {
    fn layout(&self, types: &(impl Lookup<M> + ?Sized)) -> UnionLayout;
}
impl<M: Model> VariantLayout<M> for UnionType<M> {
    fn layout(&self, types: &(impl Lookup<M> + ?Sized)) -> UnionLayout {
        UnionLayout::of(
            self.candidates
                .iter()
                .map(|ty| types.get_type(*ty).layout(types)),
        )
    }
}
pub trait UnitLayout<'a, M: Model> {
    fn field_layouts(
        self,
        types: &'a (impl Lookup<M> + ?Sized),
    ) -> impl Iterator<Item = FieldLayout> + 'a;
    fn layout(self, types: &(impl Lookup<M> + ?Sized)) -> Layout;
}
impl<'a, M: Model> UnitLayout<'a, M> for UnitView<'a, M> {
    fn field_layouts(
        self,
        types: &'a (impl Lookup<M> + ?Sized),
    ) -> impl Iterator<Item = FieldLayout> + 'a {
        debug_assert!(self.variant.is_none());
        self.members
            .iter()
            .scan(Record::new::<()>(), move |record, member| {
                Some(
                    types
                        .get_type(member.member_type)
                        .layout(types)
                        .append(record),
                )
            })
    }

    fn layout(self, types: &(impl Lookup<M> + ?Sized)) -> Layout {
        if let Some(variant) = self.variant {
            let union = variant.layout(types);
            return Layout {
                size: union.size,
                align: union.align,
            };
        }
        Layout::record(self.field_layouts(types))
    }
}
