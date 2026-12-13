//! Portable keys are semantic names before linkage qualification.
use crate::artifacts::ReturnSources;
use mlc_core::ast::linear::{Callee, ExprInst};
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
    let mut funcs = std::collections::HashSet::new();
    let mut methods = std::collections::HashSet::new();
    let mut cursor = 0;
    while cursor < functions.len() + found.len() {
        let f = if cursor < functions.len() {
            &functions[cursor]
        } else {
            &found[cursor - functions.len()]
        };
        cursor += 1;
        let mut next = vec![];
        for inst in f.eir().map_err(|e| e.to_string())?.instruction_stream() {
            let ExprInst::Call {
                callee,
                result_type: Some(ty),
                ..
            } = inst
            else {
                continue;
            };
            if package.return_sources(callee).is_some() || !mlc_securer::carries(*ty, package) {
                continue;
            }
            match callee {
                Callee::Function(id) if funcs.insert(*id) => {
                    if let Some(body) = package
                        .file(id.file_id())
                        .unwrap()
                        .function_instances
                        .get(id)
                    {
                        next.push(Function::Func(body.clone()));
                    }
                }
                Callee::Interface(id) if methods.insert(*id) => {
                    if let Some(body) = package
                        .file(id.file_id())
                        .unwrap()
                        .interface_instances
                        .get(id)
                    {
                        next.push(Function::Interface(body.clone()));
                    }
                }
                _ => {}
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
            match f {
                Function::Func(b) => {
                    if package.function_sources.get(&b.symbol) == Some(&sources) {
                        continue;
                    }
                    let symbol = package.get_function(b.symbol, false);
                    if symbol.exported
                        && !package
                            .file(b.symbol.file_id())
                            .unwrap()
                            .function_instances
                            .contains_key(&b.symbol)
                    {
                        exported.insert(symbol.name.clone(), sources.clone());
                    }
                    package.function_sources.insert(b.symbol, sources);
                }
                Function::Interface(b) => {
                    if package.interface_sources.get(&b.symbol) == Some(&sources) {
                        continue;
                    }
                    let symbol = package.get_interface(b.symbol, false);
                    if symbol.exported
                        && !package
                            .file(b.symbol.file_id())
                            .unwrap()
                            .interface_instances
                            .contains_key(&b.symbol)
                    {
                        exported.insert(symbol.name.clone(), sources.clone());
                    }
                    package.interface_sources.insert(b.symbol, sources);
                }
            }
            changed = true;
        }
        if !changed {
            return Ok(exported);
        }
    }
}
