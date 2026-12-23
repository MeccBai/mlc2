use super::*;
use crate::ast::ops::*;
use crate::ast::{
    config::TargetLayout,
    symbols::{EnumBool, SymbolTable},
    types::{base_type::DataType, unit_type::UnitMember},
};
use mlc_type::{TypeLayout, VariantLayout};

#[test]
fn pair_offsets_follow_pointer_width_and_length_alignment() {
    for width in [4, 8] {
        let target = TargetLayout {
            ptr_size: width,
            ptr_align: width,
        };
        let view = target.str_layout();
        assert_eq!(
            (
                view.data.offset,
                view.data.size,
                view.length.offset,
                view.length.size
            ),
            (0, width, 8, 8)
        );
        assert_eq!((view.size, view.align), (16, 8));
        let resource = target.resource_layout();
        assert_eq!(
            (resource.length.offset, resource.size, resource.align),
            (width, width * 2, width)
        );
        let mut symbols = SymbolTable::new();
        symbols.types.layout = target;
        let byte = symbols.get_base(DataType::Integer, 8, false);
        let owned = CompileType::Ref(RefType::new(byte, 1, true).owned());
        assert_eq!(owned.layout(&symbols), resource.into());
        assert_eq!(CompileType::Str.layout(&symbols), view.into());
    }
}

#[test]
fn record_padding_is_part_of_array_stride_and_union_storage() {
    let mut symbols = SymbolTable::new();
    let byte = symbols.get_base(DataType::Integer, 8, false);
    let wide = symbols.get_base(DataType::Integer, 64, false);
    let mut unit = UnitType::empty();
    assert_eq!(unit.layout(&symbols), Layout { size: 0, align: 1 });
    for (index, member_type) in [byte, wide, byte].into_iter().enumerate() {
        unit.members.push(UnitMember {
            name: index.to_string(),
            member_type,
            public: true,
        });
    }
    assert_eq!(
        unit.field_layouts(&symbols)
            .map(|field| field.offset)
            .collect::<Vec<_>>(),
        [0, 8, 16]
    );
    let record = symbols
        .types
        .insert("Record".into(), CompileType::Unit(unit));
    for length in [0, 3] {
        assert_eq!(
            CompileType::List(ListType::new(record, length)).layout(&symbols),
            Layout {
                size: 24 * length,
                align: 8
            }
        );
    }
    let bytes = symbols
        .types
        .insert("bytes".into(), CompileType::List(ListType::new(byte, 25)));
    let variant = UnionType {
        propagate: false,
        candidates: vec![record, bytes],
    }
    .layout(&symbols);
    assert_eq!(
        (
            variant.tag.offset,
            variant.tag.size,
            variant.payload.offset,
            variant.payload.size
        ),
        (0, 4, 8, 32)
    );
    assert_eq!((variant.size, variant.align), (40, 8));
}
