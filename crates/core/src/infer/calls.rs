//! Bind generic parameters before constructing a concrete EIR call or aggregate.
use crate::ast::{
    Config, GenericIndex, TypeIndex, function::InterfaceSymbol, linear::EirError,
    symbols::Resolution, types::UnitType,
};
use crate::diagnostic::error::{CompileError, IllegalUseError, ResolveError};
use crate::parser::out::Span;
use std::collections::HashMap;

pub(crate) type Bindings = HashMap<GenericIndex, TypeIndex>;
type Parameters = HashMap<String, GenericIndex>;

fn report(config: &mut Config, error: IllegalUseError, span: Span) -> EirError {
    config.submit_error(CompileError::IllegalUse(error), span);
    EirError { span }
}

fn bind(
    config: &mut Config,
    expected: TypeIndex,
    actual: TypeIndex,
    bindings: &mut Bindings,
    parameters: &Parameters,
    span: Span,
    symbols: &mut dyn Resolution,
) -> Result<(), EirError> {
    if actual.is_empty() {
        return Err(report(config, IllegalUseError::ArgumentCountMismatch, span));
    }
    super::generics::infer(expected, actual, bindings, parameters, symbols)
        .map_err(|error| report(config, error, span))
}

fn complete(
    config: &mut Config,
    names: &[String],
    parameters: &Parameters,
    bindings: Bindings,
    span: Span,
) -> Result<Bindings, EirError> {
    for name in names {
        if !bindings.contains_key(&parameters[name]) {
            return Err(report(
                config,
                IllegalUseError::GenericInferenceMissing { name: name.clone() },
                span,
            ));
        }
    }
    Ok(bindings)
}

// Only fill missing parameters from a matching result shape. Concrete arguments
// still determine their own type, so ordinary return conversions remain valid.
pub(crate) fn result_bindings(
    ret: TypeIndex,
    expected: TypeIndex,
    names: &Parameters,
    symbols: &mut dyn Resolution,
) -> Bindings {
    let mut hints = Bindings::new();
    if ret.is_generic(symbols)
        && super::generics::infer(ret, expected, &mut hints, names, symbols).is_err()
    {
        hints.clear();
    }
    hints
}

pub(crate) fn call_bindings(
    config: &mut Config,
    params: &[(TypeIndex, String)],
    receiver: Option<TypeIndex>,
    names: &[String],
    parameters: &Parameters,
    mut bindings: Bindings,
    hints: Bindings,
    values: impl ExactSizeIterator<Item = TypeIndex>,
    span: Span,
    symbols: &mut dyn Resolution,
) -> Result<Bindings, EirError> {
    let pack = params
        .last()
        .and_then(|(t, _)| crate::ast::types::pack::parameter(*t, symbols));
    let variadic = pack.is_some() || params.last().is_some_and(|(_, name)| name == "...");
    let fixed = params.len() - usize::from(variadic);
    let required = fixed + usize::from(receiver.is_some());
    if values.len() < required || (!variadic && values.len() != required) {
        return Err(report(config, IllegalUseError::ArgumentCountMismatch, span));
    }
    let expected = receiver
        .into_iter()
        .chain(params[..fixed].iter().map(|(ty, _)| *ty));
    let mut values = values;
    for (expected, actual) in expected.zip(values.by_ref()) {
        if receiver.is_some() && bindings.len() == parameters.len() {
            break;
        }
        if actual.is_empty() && receiver.is_none() {
            config.submit_error(CompileError::Resolve(ResolveError::MissingType), span);
            return Err(EirError { span });
        }
        if !actual.is_empty() && expected.is_integer(symbols) && actual.is_integer(symbols) {
            continue;
        }
        bind(
            config,
            expected,
            actual,
            &mut bindings,
            parameters,
            span,
            symbols,
        )?;
    }
    if let Some(id) = pack {
        let tail = values.collect::<Vec<_>>();
        if tail.iter().any(|t| t.is_empty()) {
            return Err(report(config, IllegalUseError::CannotInferType, span));
        }
        bindings.insert(id, crate::ast::types::pack::intern(tail, symbols));
    }
    for (key, ty) in hints {
        bindings.entry(key).or_insert(ty);
    }
    if bindings.len() < parameters.len() {
        infer_requirement_outputs(config, names, parameters, &mut bindings, span, symbols)?;
    }
    complete(config, names, parameters, bindings, span)
}

// For I: Constraint<T>, match the declared output of a nullary method
// against its implementation, then bind T in the caller's generic space.
fn infer_requirement_outputs(
    config: &mut Config,
    names: &[String],
    parameters: &Parameters,
    bindings: &mut Bindings,
    span: Span,
    symbols: &mut dyn Resolution,
) -> Result<(), EirError> {
    use crate::ast::generic::Constraints;
    for name in names {
        let id = parameters[name];
        let Some(&owner) = bindings.get(&id) else {
            continue;
        };
        let Some((template, args)) = symbols.get_generic(id).application.clone() else {
            continue;
        };
        let requirement = symbols.get_generic(template).clone();
        if requirement.parameters.len() != args.len() {
            continue;
        }
        let locals = requirement
            .parameters
            .iter()
            .map(|&p| (symbols.get_generic(p).name.clone(), p))
            .collect();
        let mut outputs = Bindings::new();
        for rule in requirement.requires {
            let Constraints::Interface(method) = rule else {
                continue;
            };
            let Some(pattern) = method.ret_type else {
                continue;
            };
            if !method.params.is_empty() || !pattern.is_generic(symbols) {
                continue;
            }
            let Some(index) = method.implementation(config, owner, symbols, span) else {
                if config.is_poisoned() {
                    return Err(EirError { span });
                }
                continue;
            };
            let implementation = symbols.get_interface_regular(index);
            if implementation.public
                && let Some(actual) = implementation.ret_type
            {
                bind(
                    config,
                    pattern,
                    actual,
                    &mut outputs,
                    &locals,
                    span,
                    symbols,
                )?;
            }
        }
        for (p, arg) in requirement.parameters.iter().zip(args) {
            if let Some(&actual) = outputs.get(p)
                && arg.is_generic(symbols)
            {
                bind(config, arg, actual, bindings, parameters, span, symbols)?;
            }
        }
    }
    Ok(())
}

pub(crate) fn associated_bindings(
    config: &mut Config,
    symbol: &InterfaceSymbol,
    owner: TypeIndex,
    values: impl Iterator<Item = TypeIndex>,
    span: Span,
    symbols: &mut dyn Resolution,
) -> Result<Bindings, EirError> {
    let mut bindings = Bindings::new();
    bind(
        config,
        symbol.owner,
        owner,
        &mut bindings,
        &symbol.generic_map,
        span,
        symbols,
    )?;
    for ((expected, _), actual) in symbol.params.iter().zip(values) {
        if bindings.len() == symbol.generic_map.len() {
            break;
        }
        bind(
            config,
            *expected,
            actual,
            &mut bindings,
            &symbol.generic_map,
            span,
            symbols,
        )?;
    }
    Ok(bindings)
}

pub(crate) fn aggregate_bindings(
    config: &mut Config,
    unit: &UnitType,
    values: impl Iterator<Item = (Span, TypeIndex)>,
    span: Span,
    symbols: &mut dyn Resolution,
) -> Result<Bindings, EirError> {
    let mut bindings = Bindings::new();
    for (member, (at, actual)) in unit.members.iter().zip(values) {
        if actual.is_empty() {
            return Err(report(config, IllegalUseError::CannotInferType, at));
        }
        if symbols.get_type(member.member_type).is_generic(symbols) {
            bind(
                config,
                member.member_type,
                actual,
                &mut bindings,
                &unit.generic_map,
                at,
                symbols,
            )?;
        }
    }
    complete(config, &unit.generics, &unit.generic_map, bindings, span)
}
