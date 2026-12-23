use super::*;
use crate::ast::SymbolTable;
use crate::ast::{arena::get_ident, types::unit_type::UnitTypeOps};
use crate::diagnostic::error::ErrorHandle;
use crate::diagnostic::warning::WarningHandle;
use crate::parser::out::TempUnit;
use crate::parser::out::{TempGenericParam, TempPath, TempType, TempVisibility};

#[test]
fn unconstrained_generic_is_kept_and_can_be_instantiated() {
    let mut config = crate::ast::config::GlobalConfig::for_file(
        crate::ast::config::FileId::new(1),
        Vec::new(),
        String::new(),
        String::new(),
        ErrorHandle::new("test".into()),
        WarningHandle::new("test".into()),
    );
    let mut symbols = SymbolTable::new();
    let span = (0..1).into();
    let name = config.symbol_name("Box");
    let prototype = TempUnit {
        aliases: vec![],
        primary: false,
        macro_units: vec![],
        resource: None,
        is_union: false,
        propagate: false,
        visibility: TempVisibility::Private,
        name: name.clone(),
        name_span: span,
        generics: vec![TempGenericParam {
            receiver_slot: None,
            specialization: None,
            const_type: None,
            name: "T".into(),
            name_span: span,
            constraint: None,
            argument_owner: None,
            constraint_args: vec![],
        }],
        members: Vec::new(),
        attributes: Vec::new(),
    };
    let (unit, _) = UnitType::finalize(&mut config, prototype, &mut symbols);
    assert_eq!(unit.generics, ["T"]);
    let parameter = symbols.generics.parameters.get(unit.generic_map["T"]);
    assert!(!parameter.type_pack);
    assert!(parameter.projection.is_none());
    symbols.generics.units.insert(get_ident(&name), unit);

    let arg = TempType::Generic {
        base: TempPath {
            segments: vec!["Box".into()],
        },
        args: vec![(
            TempType::Path(TempPath {
                segments: vec!["bool".into()],
            }),
            span,
        )],
    };
    assert!(resolve_type(&mut config, (arg, span), &mut symbols, None).is_some());
    assert!(config.error_handle().errors.is_empty());
}
