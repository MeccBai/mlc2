use crate::ast::types::pack;
use crate::ast::{GenericIndex, TypeIndex, symbols::Resolution, types::CompileType};
use crate::diagnostic::error::IllegalUseError;
use std::collections::HashMap;

pub(super) fn sequence(
    pattern: &[TypeIndex],
    actual: &[TypeIndex],
    bindings: &mut HashMap<GenericIndex, TypeIndex>,
    names: &HashMap<String, GenericIndex>,
    s: &mut dyn Resolution,
) -> Result<(), IllegalUseError> {
    let packs = pattern
        .iter()
        .filter(|&&t| pack::parameter(t, s).is_some())
        .count();
    let extra = actual
        .len()
        .checked_sub(pattern.len() - packs)
        .ok_or(IllegalUseError::GenericCountMismatch)?;
    if (packs == 0 && extra != 0) || (packs > 0 && extra % packs != 0) {
        return Err(IllegalUseError::GenericCountMismatch);
    }
    let mut at = 0;
    for &t in pattern {
        let ty = if pack::parameter(t, s).is_some() {
            let end = at + extra / packs;
            let bound = pack::intern(actual[at..end].to_vec(), s);
            at = end;
            bound
        } else {
            at += 1;
            actual[at - 1]
        };
        infer(t, ty, bindings, names, s)?;
    }
    Ok(())
}
pub(crate) fn infer(
    expected: TypeIndex,
    found: TypeIndex,
    bindings: &mut HashMap<GenericIndex, TypeIndex>,
    names: &HashMap<String, GenericIndex>,
    symbols: &mut dyn Resolution,
) -> Result<(), IllegalUseError> {
    let target = symbols.get_type(expected).unqualified(symbols).clone();
    let actual = symbols.get_type(found).unqualified(symbols).clone();
    match (target, actual) {
        (CompileType::Generic(index), _) if names.values().any(|value| *value == index) => {
            let found = found.with_immutability(false, symbols);
            if let Some(previous) = bindings.get(&index) {
                if !previous.type_check(false, &found, symbols) {
                    return Err(IllegalUseError::GenericInferenceConflict {
                        name: names
                            .iter()
                            .find(|(_, value)| **value == index)
                            .unwrap()
                            .0
                            .clone(),
                        expected: previous.format(symbols),
                        found: found.format(symbols),
                    });
                }
            } else {
                bindings.insert(index, found);
            }
            Ok(())
        }
        (CompileType::Ref(a), CompileType::Ref(b))
            if (!a.ownership || b.ownership)
                && a.level == b.level
                && (!a.mut_base || b.mut_base) =>
        {
            infer(a.base, b.base, bindings, names, symbols)
        }
        (CompileType::List(a), CompileType::List(b)) if a.length == b.length => {
            infer(a.element_type, b.element_type, bindings, names, symbols)
        }
        (CompileType::Function(a), CompileType::Function(b))
            if (a.params.len() == b.params.len() || pack::unresolved(&a.params, symbols))
                && a.c_abi == b.c_abi
                && a.variadic == b.variadic
                && b.contract.fits(
                    &a.contract,
                    b.params.iter().copied().map(Some),
                    b.returns,
                    symbols,
                )
                && a.returns.is_some() == b.returns.is_some() =>
        {
            sequence(&a.params, &b.params, bindings, names, symbols)?;
            if let Some((expected, found)) = a.returns.zip(b.returns) {
                infer(expected, found, bindings, names, symbols)?;
            }
            Ok(())
        }
        (CompileType::Unit(a), CompileType::Unit(b))
            if a.is_tuple()
                && b.is_tuple()
                && b.application.is_none()
                && a.application.is_some() =>
        {
            sequence(
                &a.application.unwrap().arguments,
                &[],
                bindings,
                names,
                symbols,
            )
        }
        (CompileType::Unit(a), CompileType::Unit(b))
            if a.application.is_some() && b.application.is_some() =>
        {
            let both_tuple = a.is_tuple() && b.is_tuple();
            let a = a.application.unwrap();
            let b = b.application.unwrap();
            if a.same_template(&b) || both_tuple {
                return sequence(&a.arguments, &b.arguments, bindings, names, symbols);
            }
            Err(mismatch(expected, found, names, symbols))
        }
        _ if expected.type_check(false, &found, symbols) => Ok(()),
        _ => Err(mismatch(expected, found, names, symbols)),
    }
}

fn mismatch(
    expected: TypeIndex,
    found: TypeIndex,
    names: &HashMap<String, GenericIndex>,
    symbols: &dyn Resolution,
) -> IllegalUseError {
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
