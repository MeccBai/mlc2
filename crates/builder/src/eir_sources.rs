//! Portable keys are semantic names before linkage qualification.
use crate::artifacts::ReturnSources;
use mlc_core::ast::linear::Callable;
use mlc_core::ast::{Function, config::FileId, symbols::PackageSymbolTable};
use mlc_diagnostic::Report;
use std::collections::{HashMap, VecDeque};
use std::path::Path;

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
pub fn infer<'a>(
    package: &mut PackageSymbolTable,
    functions: &[&Function],
    path: impl Fn(FileId) -> &'a Path,
) -> Result<ReturnSources, Report> {
    let mut exported = ReturnSources::new();

    let candidates: Vec<_> = functions
        .iter()
        .copied()
        .filter(|f| {
            let result = match f {
                Function::Func(b) => package.get_function(b.symbol, false).ret_type,
                Function::Interface(b) => package.get_interface(b.symbol, false).ret_type,
            };
            result.is_some_and(|ty| mlc_securer::carries(ty, package))
        })
        .collect();
    // Wake only consumers of a changed summary. Seed leaves first. Recursive
    // groups share this private work queue until the fixed point is reached.
    let mut callers = HashMap::<Callable, Vec<usize>>::new();
    let mut ready = VecDeque::new();
    let nodes: std::collections::HashSet<_> = candidates.iter().map(|f| Callable::of(f)).collect();
    for (i, f) in candidates.iter().enumerate() {
        let mut leaf = true;
        for call in f.eir().map_err(|e| e.to_string())?.calls() {
            if let Some(node) = Callable::from_call(call.callee)
                && nodes.contains(&node)
            {
                callers.entry(node).or_default().push(i);
                leaf = false;
            }
        }
        if leaf {
            ready.push_front(i)
        } else {
            ready.push_back(i)
        }
    }
    let mut queued = vec![true; candidates.len()];
    while let Some(i) = ready.pop_front() {
        queued[i] = false;
        let f = candidates[i];
        let body = f.eir().map_err(|e| e.to_string())?;
        let sources = mlc_securer::return_sources(body, package)
            .map_err(|e| crate::eir::safety_report(path(Callable::of(f).file()), e))?;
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
        for &caller in callers.get(&node).into_iter().flatten() {
            if !std::mem::replace(&mut queued[caller], true) {
                ready.push_front(caller);
            }
        }
    }
    Ok(exported)
}
