//! Portable keys are semantic names before linkage qualification.
use crate::artifacts::ReturnSources;
use mlc_core::ast::linear::Callable;
use mlc_core::ast::types::TypeLookup;
use mlc_core::ast::{Function, config::FileId, symbols::PackageSymbolTable};
use mlc_diagnostic::Report;
use std::path::Path;

// Templates in other modules acquire concrete bodies only at the use site.
fn instances(
    package: &PackageSymbolTable,
    functions: &[Function],
) -> Result<Vec<Function>, Report> {
    let mut found = vec![];
    let mut seen = std::collections::HashSet::new();
    let mut cursor = 0;
    while cursor < functions.len() + found.len() {
        let f = if cursor < functions.len() {
            &functions[cursor]
        } else {
            &found[cursor - functions.len()]
        };
        cursor += 1;
        let mut next = vec![];
        for call in f.eir().map_err(|e| e.to_string())?.calls() {
            let Some(ty) = call.result_type else {
                continue;
            };
            if package.return_sources(call.callee).is_some() || !mlc_securer::carries(ty, package) {
                continue;
            }
            if let Some(node) = Callable::from_call(call.callee)
                && seen.insert(node)
                && let Some(instance) = node.instance(package.file(node.file()).unwrap())
            {
                next.push(instance);
            }
        }
        found.extend(next);
    }
    Ok(found)
}

pub fn install(package: &mut PackageSymbolTable, file: FileId, sources: &ReturnSources) {
    if sources.is_empty() {
        return;
    }
    let arena = package.file(file).unwrap();
    let funcs: Vec<_> = arena
        .functions
        .entries()
        .filter_map(|(_, id, s)| sources.get(&s.name).map(|v| (id, v.clone())))
        .collect();
    let methods: Vec<_> = arena
        .interfaces
        .entries()
        .filter_map(|(_, id, s)| sources.get(&s.name).map(|v| (id, v.clone())))
        .collect();
    package.function_sources.extend(funcs);
    package.interface_sources.extend(methods);
}

/// Start with unknown calls retaining all arguments. Revisit forward calls until
/// no source set can shrink further, including mutually recursive definitions.
pub fn infer(
    package: &mut PackageSymbolTable,
    functions: &[Function],
    path: &Path,
) -> Result<ReturnSources, Report> {
    let mut exported = ReturnSources::new();
    let extra = instances(package, functions)?;
    let candidates: Vec<_> = functions
        .iter()
        .chain(&extra)
        .filter(|f| {
            let result = match f {
                Function::Func(b) => package.get_function(b.symbol, false).ret_type,
                Function::Interface(b) => package.get_interface(b.symbol, false).ret_type,
            };
            result.is_some_and(|ty| mlc_securer::carries(ty, package))
        })
        .collect();
    loop {
        let mut changed = false;
        for f in &candidates {
            let body = f.eir().map_err(|e| e.to_string())?;
            let sources = mlc_securer::return_sources(body, package)
                .map_err(|e| crate::eir::safety_report(path, e))?;
            let node = Callable::of(f);
            let (name, exported_symbol) = match node {
                Callable::Function(id) => {
                    if package.function_sources.get(&id) == Some(&sources) {
                        continue;
                    }
                    package.function_sources.insert(id, sources.clone());
                    let symbol = package.get_function(id, false);
                    (&symbol.name, symbol.exported)
                }
                Callable::Interface(id) => {
                    if package.interface_sources.get(&id) == Some(&sources) {
                        continue;
                    }
                    package.interface_sources.insert(id, sources.clone());
                    let symbol = package.get_interface(id, false);
                    (&symbol.name, symbol.exported)
                }
            };
            if exported_symbol && !node.is_instance(package.file(node.file()).unwrap()) {
                exported.insert(name.clone(), sources);
            }
            changed = true;
        }
        if !changed {
            return Ok(exported);
        }
    }
}
