//! Type inference metadata and diagnostics for the active module.
use super::calls::{Bindings, Parameters};
use crate::ast::symbols::SymbolLookup;
use crate::ast::{
    GenericIndex, TypeIndex,
    symbols::InferenceContext,
    types::{CompilerTypes, UnitType, pack},
};
use crate::diagnostic::error::IllegalUseError;
use mlc_type::infer::generics::{Error, GenericContext, Inference};

impl GenericContext<CompilerTypes> for dyn InferenceContext + '_ {
    fn pack_parameter(&self, ty: TypeIndex) -> Option<GenericIndex> {
        pack::parameter(ty, self)
    }
    fn intern_pack(&mut self, types: Vec<TypeIndex>) -> TypeIndex {
        pack::intern(types, self)
    }
    fn arguments<'a>(&self, unit: &'a UnitType) -> Option<&'a [TypeIndex]> {
        unit.application.as_ref().map(|a| a.arguments.as_slice())
    }
    fn is_tuple(&self, unit: &UnitType) -> bool {
        unit.is_tuple()
    }
    fn same_template(&self, a: &UnitType, b: &UnitType) -> bool {
        a.application
            .as_ref()
            .zip(b.application.as_ref())
            .is_some_and(|(a, b)| a.same_template(b))
    }
}

pub(super) fn sequence(
    pattern: &[TypeIndex],
    actual: &[TypeIndex],
    bindings: &mut Bindings,
    parameters: &Parameters,
    symbols: &mut dyn InferenceContext,
) -> Result<(), IllegalUseError> {
    Inference::<CompilerTypes, _> {
        context: symbols,
        parameters,
    }
    .sequence(pattern, actual, bindings)
    .map_err(|e| diagnostic(e, parameters, symbols))
}

pub(crate) fn infer(
    expected: TypeIndex,
    found: TypeIndex,
    bindings: &mut Bindings,
    parameters: &Parameters,
    symbols: &mut dyn InferenceContext,
) -> Result<(), IllegalUseError> {
    Inference::<CompilerTypes, _> {
        context: symbols,
        parameters,
    }
    .infer(expected, found, bindings)
    .map_err(|e| diagnostic(e, parameters, symbols))
}

pub(super) fn diagnostic(
    error: Error<CompilerTypes>,
    names: &Parameters,
    symbols: &dyn SymbolLookup,
) -> IllegalUseError {
    match error {
        Error::GenericCount => IllegalUseError::GenericCountMismatch,
        Error::ArgumentCount => IllegalUseError::ArgumentCountMismatch,
        Error::CannotInfer => IllegalUseError::CannotInferType,
        Error::Missing(name) => IllegalUseError::GenericInferenceMissing { name },
        Error::Conflict {
            parameter,
            expected,
            found,
        } => IllegalUseError::GenericInferenceConflict {
            name: names
                .iter()
                .find(|(_, value)| **value == parameter)
                .unwrap()
                .0
                .clone(),
            expected: expected.format(symbols),
            found: found.format(symbols),
        },
        Error::Mismatch { expected, found } => {
            let mut expected = expected.format(symbols);
            for (name, &id) in names {
                expected = expected.replace(
                    &crate::ast::symbol_name::SymbolName::generic_type(id),
                    name.rsplit("::").next().unwrap(),
                );
            }
            IllegalUseError::TypeMismatched {
                expected,
                found: found.format(symbols),
            }
        }
        Error::MissingType => unreachable!("missing argument type is a resolution error"),
    }
}
