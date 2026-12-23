use crate::TargetLayout;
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
    pub fn scalar(size: usize) -> Self {
        Self { size, align: size }
    }

    pub fn stride(self) -> usize {
        self.size
            .checked_next_multiple_of(self.align)
            .expect("layout stride overflow")
    }

    pub fn append(self, record: &mut Record) -> FieldLayout {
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

impl UnionLayout {
    pub fn of(candidates: impl IntoIterator<Item = Layout>) -> Self {
        let tag = Layout::scalar(4);
        let mut payload = Layout {
            size: 0,
            align: tag.align,
        };
        for layout in candidates {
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

impl Layout {
    pub fn record(fields: impl IntoIterator<Item = FieldLayout>) -> Layout {
        let mut result = Layout { size: 0, align: 1 };
        for field in fields {
            result.size = field.offset + field.size;
            result.align = result.align.max(field.align);
        }
        result.size = result.stride();
        result
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn target_layout_is_independent_of_the_host() {
        let target = TargetLayout {
            ptr_size: 4,
            ptr_align: 4,
        };
        assert_eq!(target.resource_layout().size, 8);
        let text = target.str_layout();
        assert_eq!((text.length.offset, text.size), (8, 16));
        let sum = UnionLayout::of([Layout::scalar(1), Layout::scalar(8)]);
        assert_eq!((sum.payload.offset, sum.size), (8, 16));
    }
}
