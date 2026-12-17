use mlc_manifest::SOURCE_SUFFIX;

use super::*;

#[test]
fn recursive_units_share_a_monotonic_file_id_allocator() {
    let global = GlobalConfig::new();
    assert_eq!(global.next_file_id(), FileId::from_target(0));
    let nested = global.clone();
    assert_eq!(nested.next_file_id(), FileId::from_target(1));
    let config = global.config(
        Vec::new(),
        "unit".into(),
        format!("unit{}", SOURCE_SUFFIX),
        ErrorHandle::new(format!("unit{}", SOURCE_SUFFIX)),
        WarningHandle::new(format!("unit{}", SOURCE_SUFFIX)),
    );
    assert_eq!(config.file_id(), FileId::from_target(2));
    assert_eq!(nested.next_file_id(), FileId::from_target(3));
}

#[test]
fn file_identity_is_explicit_and_survives_cloning() {
    let config = Config::new(
        FileId::from_target(7),
        Vec::new(),
        "unit".into(),
        format!("unit{}", SOURCE_SUFFIX),
        ErrorHandle::new(format!("unit{}", SOURCE_SUFFIX)),
        WarningHandle::new(format!("unit{}", SOURCE_SUFFIX)),
    );
    assert_eq!(config.file_id(), FileId::from_target(7));
    assert_eq!(config.clone().file_id(), config.file_id());
    assert_ne!(config.file_id(), FileId::from_target(8));
}

#[test]
fn source_line_table_is_shared_by_config_clones() {
    let mut config = Config::new(
        FileId::from_target(1),
        vec![],
        "sample".into(),
        "sample.mml".into(),
        ErrorHandle::new("sample.mml".into()),
        WarningHandle::new("sample.mml".into()),
    );
    assert!(config.source_position((0..0).into()).is_none());
    config.set_source_lines(mlc_syntax::lexer::LineTable::new("first\r\n  second\n"));
    let clone = config.clone();
    assert!(std::ptr::eq(
        config.source_lines().unwrap(),
        clone.source_lines().unwrap()
    ));
    assert_eq!(
        clone.source_position((9..15).into()),
        Some(mlc_syntax::lexer::SourcePosition { line: 2, column: 3 })
    );
}
