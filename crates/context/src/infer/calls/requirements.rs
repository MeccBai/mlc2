//! Infer missing call arguments from guaranteed interface signatures.
//! Ordinary capability validation still checks the complete contract.

use super::{Bindings, Config, ElirError, Parameters, Resolution, Span, TypeIndex, report};
use crate::ast::symbols::SymbolLookup;
use crate::ast::{
    capability, constraints,
    types::{CompileType, pack, resolve_type_with_bindings},
};
use crate::infer::generics;
use crate::parser::out::{Spanned, TempType};
use std::collections::{HashMap, HashSet};

// A projection such as return_of<F> is a computed type, not a variable
// that can be assigned the method's result. Its equality is verified later.
fn inferable(ty: TypeIndex, s: &dyn SymbolLookup) -> bool {
    !ty.is_empty()
        && ty.is_generic(s)
        && !matches!(s.get_type(ty).unqualified(s), CompileType::Generic(id)
            if s.get_generic(*id).projection.is_some())
}

/// Resolve the requirement's pattern with caller type variables substituted.
/// A method-local abstract type or unavailable projection provides no evidence.
fn pattern(
    raw: &Spanned<TempType>,
    types: &HashMap<String, TypeIndex>,
    config: &Config,
    symbols: &mut dyn Resolution,
) -> Option<TypeIndex> {
    let mut ty = &raw.0;
    while let TempType::Associated(_, inner) = ty {
        ty = &inner.0;
    }
    if let TempType::Path(path) = ty
        && let [name] = path.segments.as_slice()
        && let Some(&arg) = types.get(name)
    {
        return Some(arg);
    }
    let mut probe = config.worker();
    resolve_type_with_bindings(&mut probe, raw.clone(), symbols, types)
        .filter(|_| !probe.is_poisoned())
}

/// A later subject can bind an earlier one. Visit each bound subject once,
/// without speculating about disjunctions or repeatedly instantiating methods.
pub(super) fn infer(
    config: &mut Config,
    names: &[String],
    parameters: &Parameters,
    bindings: &mut Bindings,
    span: Span,
    symbols: &mut dyn Resolution,
) -> Result<(), ElirError> {
    let mut seen = HashSet::new();
    while bindings.len() < parameters.len() {
        let before = bindings.len();
        for name in names {
            if bindings.len() == parameters.len() {
                break;
            }
            let id = parameters[name];
            let Some(&subject) = bindings.get(&id) else {
                continue;
            };
            if !seen.insert(id) || subject.is_empty() {
                continue;
            }
            let Some(bound) = symbols.get_generic(id).bound.clone() else {
                continue;
            };
            if !bound.args.iter().any(|t| inferable(*t, symbols)) {
                continue;
            }
            let decl = constraints::declaration(bound.id, symbols);
            let Some(summary) = decl.summary.clone() else {
                continue;
            };
            let args = std::iter::once(subject)
                .chain(bound.args.iter().copied())
                .collect();
            let count = decl.syntax.parameters.len();
            let variadic = decl.variadic;
            let Some(args) = pack::bind(config, args, count, variadic, span, symbols) else {
                return Err(ElirError { span });
            };
            // Composed capabilities can rename their formals. Resolve a
            // guaranteed method in its own original module, substituting
            // the caller's symbolic slots with the summary's argument map.
            for (method, definition, slots) in summary.method_inferences() {
                let evidence = capability::scoped(config, symbols, definition, |site, s, _| {
                    let mut types = slots
                        .iter()
                        .filter_map(|(name, &i)| args.get(i).map(|&t| (name.clone(), t)))
                        .collect::<HashMap<_, _>>();
                    types.insert("Self".into(), subject);
                    let mut evidence = Vec::new();
                    let signature = capability::inference_signature(site, s, subject, method, span)
                        .or_else(|| {
                            if bound.argument_owner.is_none() || !subject.is_ref(s) {
                                return None;
                            }
                            let base = subject.deref(s)?;
                            capability::inference_signature(site, s, base, method, span)
                        });
                    let Some((inputs, result)) = signature else {
                        return Ok(evidence);
                    };
                    if let (Some(raw), Some(actual)) = (&method.return_type, result)
                        && let Some(t) = pattern(raw, &types, site, s)
                        && inferable(t, s)
                    {
                        evidence.push((vec![t], vec![actual]));
                    }
                    let expected = method
                        .params
                        .iter()
                        .map(|p| pattern(p.ty.as_ref()?, &types, site, s))
                        .collect::<Option<Vec<_>>>();
                    if let Some(args) = expected {
                        let args = pack::expand(args, s);
                        if !args.iter().any(|t| t.is_empty())
                            && args.iter().any(|t| inferable(*t, s))
                        {
                            evidence.push((args, inputs));
                        }
                    }
                    Ok(evidence)
                });
                if let Ok(evidence) = evidence {
                    for (expected, actual) in evidence {
                        generics::sequence(&expected, &actual, bindings, parameters, symbols)
                            .map_err(|e| report(config, e, span))?;
                    }
                }
            }
        }
        if bindings.len() == before {
            break;
        }
    }
    Ok(())
}
