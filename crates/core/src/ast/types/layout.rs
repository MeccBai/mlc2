//! Runtime geometry in target bytes. Transport slots and ABI lowering are separate.
use super::{CompileType, TypeIndex, TypeLookup, UnionType, UnitType};
use crate::ast::config::TargetLayout;
use crate::diagnostic::ice::ice;
use std::alloc::Layout as Record;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub size: usize,
    pub align: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldLayout {
    pub offset: usize,
    pub size: usize,
    pub align: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PairLayout {
    pub size: usize,
    pub align: usize,
    pub data: FieldLayout,
    pub length: FieldLayout,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnionLayout {
    pub size: usize,
    pub align: usize,
    pub tag: FieldLayout,
    pub payload: FieldLayout,
}

impl Layout {
    fn scalar(size: usize) -> Self {
        Self { size, align: size }
    }

    pub fn stride(self) -> usize {
        self.size
            .checked_next_multiple_of(self.align)
            .expect("layout stride overflow")
    }

    fn append(self, record: &mut Record) -> FieldLayout {
        let field = Record::from_size_align(self.size, self.align).unwrap();
        let (next, offset) = record.extend(field).unwrap();
        *record = next;
        FieldLayout {
            offset,
            size: self.size,
            align: self.align,
        }
    }

    fn pair(self, second: Self) -> PairLayout {
        let mut record = Record::new::<()>();
        let data = self.append(&mut record);
        let length = second.append(&mut record);
        PairLayout {
            size: record.pad_to_align().size(),
            align: record.align(),
            data,
            length,
        }
    }
}

impl From<PairLayout> for Layout {
    fn from(pair: PairLayout) -> Self {
        Self {
            size: pair.size,
            align: pair.align,
        }
    }
}

impl TargetLayout {
    pub fn pointer_layout(self) -> Layout {
        Layout {
            size: self.ptr_size,
            align: self.ptr_align,
        }
    }
    pub fn str_layout(self) -> PairLayout {
        self.pointer_layout().pair(Layout::scalar(8))
    }
    pub fn resource_layout(self) -> PairLayout {
        self.pointer_layout().pair(self.pointer_layout())
    }
}

impl TypeIndex {
    pub fn layout(&self, types: &(impl TypeLookup + ?Sized)) -> Layout {
        types.get_type(*self).layout(types)
    }
}

impl CompileType {
    pub fn layout(&self, types: &(impl TypeLookup + ?Sized)) -> Layout {
        match self {
            Self::Qualified { base, .. } => base.layout(types),
            Self::TypePack(_) | Self::MacroType(_) => {
                panic!("Macro metadata has no runtime layout")
            }
            Self::Generic(_) => ice("Cannot get layout of a Generic type."),
            Self::Str => types.target_layout().str_layout().into(),
            Self::Function(_) => types.target_layout().pointer_layout(),
            Self::Base(base) => Layout::scalar(base.size()),
            Self::Unit(unit) => unit.layout(types),
            Self::Ref(reference) if reference.ownership => {
                types.target_layout().resource_layout().into()
            }
            Self::Ref(_) => types.target_layout().pointer_layout(),
            Self::Enum(enm) => enm.underlying.layout(types),
            Self::List(list) => {
                let element = list.element_type.layout(types);
                Layout {
                    size: element
                        .stride()
                        .checked_mul(list.length)
                        .expect("array layout overflow"),
                    align: element.align,
                }
            }
        }
    }
}

impl UnitType {
    pub fn field_layouts<'a>(
        &'a self,
        types: &'a (impl TypeLookup + ?Sized),
    ) -> impl Iterator<Item = FieldLayout> + 'a {
        debug_assert!(self.variant.is_none());
        self.members
            .iter()
            .scan(Record::new::<()>(), move |record, member| {
                Some(member.member_type.layout(types).append(record))
            })
    }

    pub fn layout(&self, types: &(impl TypeLookup + ?Sized)) -> Layout {
        if let Some(variant) = &self.variant {
            let union = variant.layout(types);
            return Layout {
                size: union.size,
                align: union.align,
            };
        }
        let mut result = Layout { size: 0, align: 1 };
        for field in self.field_layouts(types) {
            result.size = field.offset + field.size;
            result.align = result.align.max(field.align);
        }
        result.size = result.stride();
        result
    }
}

impl UnionType {
    pub fn layout(&self, types: &(impl TypeLookup + ?Sized)) -> UnionLayout {
        let tag = Layout::scalar(4);
        let mut payload = Layout {
            size: 0,
            align: tag.align,
        };
        for ty in &self.candidates {
            let layout = ty.layout(types);
            payload.align = payload.align.max(layout.align);
            payload.size = payload.size.max(layout.size);
        }
        payload.size = payload.stride();
        let pair = tag.pair(payload);
        UnionLayout {
            size: pair.size,
            align: pair.align,
            tag: pair.data,
            payload: pair.length,
        }
    }
}
