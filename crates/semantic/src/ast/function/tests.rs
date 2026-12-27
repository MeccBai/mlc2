use super::*;
use crate::diagnostic::error::{ErrorHandle, ErrorInfo};
use crate::diagnostic::warning::WarningHandle;
use crate::parser::out::TempPath;

#[test]
fn unknown_interface_owner_reports_owner_span() {
    let mut config = crate::ast::config::GlobalConfig::for_file(
        crate::ast::config::FileId::new(1),
        Vec::new(),
        String::new(),
        String::new(),
        ErrorHandle::new("test".into()),
        WarningHandle::new("test".into()),
    );
    let mut symbols = SymbolTable::new();
    let span = (4..17).into();
    let prototype = TempInterfaceSymbol {
        writes: vec![],
        macro_generated: false,
        receiver_span: None,
        receiver_slot: None,
        visibility: TempVisibility::Private,
        owner: Some((
            TempPath {
                segments: vec!["Missing".into()],
            },
            span,
        )),
        owner_args: vec![],
        receiver: crate::parser::out::ReceiverKind::None,
        name: "run".into(),
        name_span: span,
        generics: Vec::new(),
        params: Vec::new(),
        return_type: None,
        attributes: Vec::new(),
    };

    bind_interface(&mut config, prototype, &mut symbols);
    assert!(config.error_handle().errors.contains(&ErrorInfo::new(
        CompileError::Resolve(ResolveError::UnknownType),
        span,
    )));
}
