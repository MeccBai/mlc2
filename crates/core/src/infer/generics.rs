use crate::ast::{GenericIndex, TypeIndex, symbols::Resolution, types::CompileType};
use crate::diagnostic::error::IllegalUseError;
use std::collections::HashMap;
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
            if a.params.len() == b.params.len()
                && a.c_abi == b.c_abi
                && a.variadic == b.variadic
                && a.returns.is_some() == b.returns.is_some() =>
        {
            for (expected, found) in a
                .params
                .into_iter()
                .zip(b.params)
                .chain(a.returns.into_iter().zip(b.returns))
            {
                infer(expected, found, bindings, names, symbols)?;
            }
            Ok(())
        }
        (CompileType::Unit(a), CompileType::Unit(b))
            if a.application.is_some() && b.application.is_some() =>
        {
            let a = a.application.unwrap();
            let b = b.application.unwrap();
            if a.template == b.template && a.arguments.len() == b.arguments.len() {
                for (a, b) in a.arguments.into_iter().zip(b.arguments) {
                    infer(a, b, bindings, names, symbols)?;
                }
                return Ok(());
            }
            Err(mismatch(expected, found, symbols))
        }
        _ if expected.type_check(false, &found, symbols) => Ok(()),
        _ => Err(mismatch(expected, found, symbols)),
    }
}

fn mismatch(expected: TypeIndex, found: TypeIndex, symbols: &dyn Resolution) -> IllegalUseError {
    IllegalUseError::TypeMismatched {
        expected: expected.format(symbols),
        found: found.format(symbols),
    }
}
