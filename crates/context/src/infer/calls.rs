//! Bind generic parameters before constructing a concrete ELIR call or aggregate.
use crate::ast::{
    Config, TypeIndex,
    function::InterfaceSymbol,
    linear::ElirError,
    symbols::{InferenceContext, Resolution},
    types::{CompilerTypes, UnitType},
};
use crate::diagnostic::error::{CompileError, IllegalUseError, ResolveError};
use crate::parser::out::Span;
use mlc_type::infer::generics::{Error, Inference};

pub type Bindings = mlc_type::infer::generics::Bindings<CompilerTypes>;
pub(super) type Parameters = mlc_type::infer::generics::Parameters<CompilerTypes>;
mod requirements;
pub use requirements::infer as infer_requirements;

fn report(config: &mut Config, error: IllegalUseError, span: Span) -> ElirError {
    config.submit_error(CompileError::IllegalUse(error), span);
    ElirError { span }
}

fn finish(
    config: &mut Config,
    names: &[String],
    parameters: &Parameters,
    mut bindings: Bindings,
    span: Span,
    symbols: &mut dyn Resolution,
) -> Result<Bindings, ElirError> {
    requirements::infer(config, names, parameters, &mut bindings, span, symbols)?;
    Inference::<CompilerTypes, _> {
        context: symbols as &mut dyn InferenceContext,
        parameters,
    }
    .complete(names, bindings)
    .map_err(|e| {
        report(
            config,
            super::generics::diagnostic(e, parameters, symbols),
            span,
        )
    })
}

pub fn result_bindings(
    ret: TypeIndex,
    expected: TypeIndex,
    names: &Parameters,
    symbols: &mut dyn InferenceContext,
) -> Bindings {
    Inference::<CompilerTypes, _> {
        context: symbols as &mut dyn InferenceContext,
        parameters: names,
    }
    .result_bindings(ret, expected)
}

pub fn call_bindings(
    config: &mut Config,
    params: &[(TypeIndex, String)],
    receiver: Option<TypeIndex>,
    names: &[String],
    parameters: &Parameters,
    bindings: Bindings,
    hints: Bindings,
    values: impl ExactSizeIterator<Item = TypeIndex>,
    span: Span,
    symbols: &mut dyn Resolution,
) -> Result<Bindings, ElirError> {
    let bindings = Inference::<CompilerTypes, _> {
        context: symbols as &mut dyn InferenceContext,
        parameters,
    }
    .call_bindings(params, receiver, bindings, hints, values)
    .map_err(|e| match e {
        Error::MissingType => {
            config.submit_error(CompileError::Resolve(ResolveError::MissingType), span);
            ElirError { span }
        }
        _ => report(
            config,
            super::generics::diagnostic(e, parameters, symbols),
            span,
        ),
    })?;
    finish(config, names, parameters, bindings, span, symbols)
}

pub fn associated_bindings(
    config: &mut Config,
    symbol: &InterfaceSymbol,
    owner: TypeIndex,
    values: impl Iterator<Item = TypeIndex>,
    span: Span,
    symbols: &mut dyn Resolution,
) -> Result<Bindings, ElirError> {
    let parameters = &symbol.generic_map;
    let mut bindings = Inference::<CompilerTypes, _> {
        context: symbols as &mut dyn InferenceContext,
        parameters,
    }
    .associated_bindings(symbol.owner, owner, &symbol.params, values)
    .map_err(|e| {
        report(
            config,
            super::generics::diagnostic(e, parameters, symbols),
            span,
        )
    })?;
    requirements::infer(
        config,
        &symbol.generics,
        &symbol.generic_map,
        &mut bindings,
        span,
        symbols,
    )?;
    Ok(bindings)
}

pub fn aggregate_bindings(
    config: &mut Config,
    unit: &UnitType,
    values: impl Iterator<Item = (Span, TypeIndex)>,
    span: Span,
    symbols: &mut dyn Resolution,
) -> Result<Bindings, ElirError> {
    let parameters = &unit.generic_map;
    let bindings = Inference::<CompilerTypes, _> {
        context: symbols as &mut dyn InferenceContext,
        parameters,
    }
    .aggregate_bindings(unit.members.iter().map(|member| member.member_type), values)
    .map_err(|(at, e)| {
        report(
            config,
            super::generics::diagnostic(e, parameters, symbols),
            at,
        )
    })?;
    finish(config, &unit.generics, parameters, bindings, span, symbols)
}
