use super::*;
use crate::ast::{Config, GenericIndex};
use crate::ast::{
    symbols::SymbolTable,
    types::{base_type::DataType, pack},
};
use crate::diagnostic::error::{CompileError, IllegalUseError, ResolveError};
use crate::diagnostic::{
    error::{ErrorHandle, ErrorInfo},
    warning::WarningHandle,
};
use std::collections::HashMap;

fn config() -> Config {
    crate::ast::config::GlobalConfig::for_file(
        crate::ast::config::FileId::new(1),
        Vec::new(),
        String::new(),
        String::new(),
        ErrorHandle::new("test".into()),
        WarningHandle::new("test".into()),
    )
}

fn parameter(symbols: &mut SymbolTable, name: &str, type_pack: bool) -> GenericIndex {
    let mut param = GenericParameter::empty(name.to_owned());
    param.type_pack = type_pack;
    symbols.generics.parameters.insert(name.to_owned(), param)
}

#[test]
fn substitution_preserves_scalar_and_pack_identity() {
    let mut config = config();
    let mut symbols = SymbolTable::new();
    let scalar = parameter(&mut symbols, "T", false);
    let tail = parameter(&mut symbols, "Args", true);
    let integer = symbols.get_base(DataType::Integer, 32, true);
    let span = (0..1).into();
    for items in [vec![], vec![integer], vec![integer, integer]] {
        let args = pack::intern(items, &mut symbols);
        let map = HashMap::from([(scalar, integer), (tail, args)]);
        assert_eq!(
            scalar.instantiation(&mut config, &map, &mut symbols, span),
            Some(integer)
        );
        assert_eq!(
            tail.instantiation(&mut config, &map, &mut symbols, span),
            Some(args)
        );
    }
    assert!(config.error_handle().errors.is_empty());
}

#[test]
fn missing_and_misshaped_arguments_keep_the_substitution_span() {
    let mut symbols = SymbolTable::new();
    let scalar = parameter(&mut symbols, "T", false);
    let tail = parameter(&mut symbols, "Args", true);
    let integer = symbols.get_base(DataType::Integer, 32, true);
    let args = pack::intern(vec![integer], &mut symbols);
    let mismatched = HashMap::from([(tail, integer), (scalar, args)]);
    let span = (4..12).into();
    for (parameter, bindings, error) in [
        (
            scalar,
            &HashMap::new(),
            CompileError::Resolve(ResolveError::UnknownGeneric),
        ),
        (
            tail,
            &mismatched,
            CompileError::IllegalUse(IllegalUseError::GenericCountMismatch),
        ),
        (
            scalar,
            &mismatched,
            CompileError::IllegalUse(IllegalUseError::GenericCountMismatch),
        ),
    ] {
        let mut config = config();
        assert_eq!(
            parameter.instantiation(&mut config, bindings, &mut symbols, span),
            None
        );
        assert!(
            config
                .error_handle()
                .errors
                .contains(&ErrorInfo::new(error, span))
        );
    }
}
