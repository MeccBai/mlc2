use super::SymbolName;
use crate::ast::types::base_type::DataType;

#[test]
fn symbol_forms_are_consistent() {
    assert_eq!(
        SymbolName::qualified(&["sys".into()], "project", "Point"),
        "sys::project::Point"
    );
    assert_eq!(SymbolName::member("Point", "get"), "Point::get");
    assert_eq!(SymbolName::callable(None, "get"), "get");
    assert_eq!(SymbolName::callable(Some("Point"), "get"), "Point::get");
    assert_eq!(
        SymbolName::generic_instance("Box", &["i32".into()]),
        "Box<i32>"
    );
    assert_eq!(SymbolName::reference("i32", 2, false), "$$i32");
    assert_eq!(SymbolName::reference("i32", 2, true), "$$mut i32");
    assert_eq!(SymbolName::reference("$mut i32", 1, false), "$($mut i32)");
    assert_eq!(SymbolName::array("i32", 4), "[i32,4]");
    assert_eq!(SymbolName::base_type(DataType::Integer, true, 32), "i32");
}

#[test]
fn module_initializer_uses_a_fixed_stable_hash() {
    let module = "std::collection::a_very_long_library_name";
    let name = SymbolName::module_initializer(module);
    assert_eq!(name, SymbolName::module_initializer(module));
    assert_ne!(
        name,
        SymbolName::module_initializer("std::collection::other")
    );
    let hash = name
        .strip_prefix("__mlc__")
        .unwrap()
        .strip_suffix("__global__init")
        .unwrap();
    assert_eq!(hash.len(), 32);
    assert!(hash.bytes().all(|byte| byte.is_ascii_hexdigit()));
}
