use super::*;
use crate::ast::ops::*;
use crate::ast::{
    config::FileId,
    types::{ListType, RefType, UnitType, ValueType, base_type::DataType, unit_type::UnitMember},
};
use mlc_type::TypeLayout;

#[test]
fn nested_queries_follow_each_indices_file_id() {
    let first_id = FileId::new(101);
    let second_id = FileId::new(102);
    let mut package = crate::ast::symbols::PackageSymbolTable::new();
    package.register(first_id).unwrap();
    package.register(second_id).unwrap();
    let first = package.file(first_id).unwrap();
    let integer = first.get_base(DataType::Integer, 32, true);
    let expected_size = integer.size(&first.types);
    let expected_align = integer.align(&first.types);
    let second = package.file_mut(second_id).unwrap();
    let list = second.types.insert(
        "foreign-array".into(),
        CompileType::List(ListType::new(integer, 3)),
    );
    let reference = second.types.insert(
        "foreign-ref".into(),
        CompileType::Ref(RefType::new(integer, 1, false)),
    );
    let qualified = second.types.insert(
        "foreign-qualified".into(),
        CompileType::Qualified {
            base: list,
            immut: true,
        },
    );
    let mut unit = UnitType::empty();
    unit.name = "Owner".into();
    unit.members.push(UnitMember {
        name: "values".into(),
        member_type: list,
        public: true,
    });
    let unit = second.types.insert("Owner".into(), CompileType::Unit(unit));
    let store = package.arenas();
    assert_eq!(integer.format(store), "i32");
    assert_eq!(list.format(store), "[i32,3]");
    assert_eq!(list.dump(store), "[i32,3]");
    assert_eq!(list.size(store), expected_size * 3);
    assert_eq!(list.align(store), expected_align);
    assert_eq!(reference.format(store), "$i32");
    assert_eq!(qualified.format(store), "val [i32,3]");
    assert_eq!(qualified.size(store), expected_size * 3);
    assert_eq!(unit.size(store), expected_size * 3);
    assert_eq!(unit.align(store), expected_align);
    assert_eq!(unit.format(store), "Owner");
    assert!(unit.dump(store).contains("values"));
}

#[test]
fn structural_types_are_canonical_and_nominal_types_remain_distinct() {
    let mut package = crate::ast::symbols::PackageSymbolTable::new();
    assert!(package.register(FileId::TYPES).is_err());
    let mut build = |file| {
        package.register(file).unwrap();
        let table = package.file_mut(file).unwrap();
        let base = table.get_base(DataType::Integer, 32, true);
        let types = &mut table.types;
        let array = types.insert("array".into(), CompileType::List(ListType::new(base, 4)));
        let reference = types.insert(
            "reference".into(),
            CompileType::Ref(RefType::new(array, 1, false)),
        );
        let qualified = reference.with_immutability(true, types);
        assert_eq!(qualified.with_immutability(false, types), reference);
        let nominal = types.insert("Item".into(), CompileType::Unit(UnitType::empty()));
        let ptr = types.insert(
            "ptr".into(),
            CompileType::Ref(RefType::new(nominal, 1, false)),
        );
        ([base, array, reference, qualified], nominal, ptr)
    };
    let a = build(FileId::new(1));
    let b = build(FileId::new(2));
    assert_eq!(a.0, b.0);
    assert!(a.0.iter().all(|index| index.file_id() == FileId::TYPES));
    assert_ne!(a.1, b.1);
    assert_ne!(a.2, b.2);
    assert!(!a.1.type_check(false, &b.1, &package));
    assert!(!a.2.type_check(false, &b.2, &package));
}
