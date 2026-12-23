use super::*;
use crate::ast::ops::*;
use crate::ast::{config::FileId, symbols::PackageSymbolTable, types::BaseType};
use mlc_type::TypeCheck;

#[test]
fn cross_arena_references_compare_types_and_preserve_reference_restrictions() {
    let mut package = PackageSymbolTable::new();
    let mut bases = vec![];
    for id in [FileId::new(1), FileId::new(2)] {
        package.register(id).unwrap();
        let ty = crate::ast::types::CompileType::Base(BaseType::base_types()[0].1.clone());
        bases.push(
            package
                .file_mut(id)
                .unwrap()
                .types
                .insert("test-i8".into(), ty),
        );
    }
    assert_eq!(bases[0], bases[1]);
    assert_eq!(bases[0].file_id(), FileId::TYPES);
    let expected = RefType::new(bases[0], 1, false);
    assert!(expected.type_check(&RefType::new(bases[1], 1, false), &package));
    assert!(expected.type_check(&RefType::new(bases[1], 1, true), &package));
    assert!(!expected.type_check(&RefType::new(bases[1], 2, false), &package));
    assert!(
        !RefType::new(bases[0], 1, true).type_check(&RefType::new(bases[1], 1, false), &package)
    );
    let different = package.file_mut(FileId::new(1)).unwrap().types.insert(
        "test-i16".into(),
        crate::ast::types::CompileType::Base(BaseType::base_types()[1].1.clone()),
    );
    assert!(!expected.type_check(&RefType::new(different, 1, false), &package));
}
