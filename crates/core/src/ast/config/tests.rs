use mlc_manifest::SOURCE_SUFFIX;

use super::*;

#[test]
fn workers_collect_independent_diagnostics_and_semantic_entries() {
    use crate::ast::semantic::Occurrence;
    use error::{CompileError, IllegalUseError};
    let global = GlobalConfig::new();
    let mut config = global.config(
        vec![],
        "unit".into(),
        "unit.mml".into(),
        ErrorHandle::new("unit.mml".into()),
        WarningHandle::new("unit.mml".into()),
    );
    config.semantic = Some(Default::default());
    let workers = std::thread::scope(|scope| {
        let jobs: Vec<_> = (0..2)
            .map(|i| {
                let shared = &config;
                scope.spawn(move || {
                    let mut body = shared.worker();
                    let span = (i..i + 1).into();
                    body.semantic.as_ref().unwrap().push(Occurrence {
                        symbol: None,
                        span,
                        ty: String::new(),
                        kind: "test",
                        definition: None,
                        parameters: vec![],
                    });
                    body.submit_error(
                        CompileError::IllegalUse(IllegalUseError::ConstantEvaluation {
                            reason: "test".into(),
                        }),
                        span,
                    );
                    body
                })
            })
            .collect();
        jobs.into_iter()
            .map(|job| job.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert!(config.semantic.as_ref().unwrap().snapshot().is_empty());
    assert!(config.error_handle().is_empty());
    for worker in workers {
        config.merge_worker(worker);
    }
    assert!(config.is_poisoned());
    assert!(!config.error_handle().is_empty());
    assert_eq!(
        config
            .semantic
            .unwrap()
            .snapshot()
            .iter()
            .map(|occurrence| occurrence.span.start)
            .collect::<Vec<_>>(),
        vec![0, 1]
    );
}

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
