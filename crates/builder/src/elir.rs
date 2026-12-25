//! Final ELIR passes shared by the normal backend and native CTFE.
mod evaluation;
mod reachability;
use crate::project::SafeConfig;
use mlc_diagnostic::{Diagnostic, Report};
use mlc_semantic::ast::{Function, config::FileId, symbols::PackageSymbolTable};
pub use reachability::{is_instance, reachable};
use std::{path::Path, sync::Arc};

pub(crate) fn check_function(
    function: &Function,
    package: &PackageSymbolTable,
    source_file: &Path,
) -> Result<(), Report> {
    let body = function.elir().map_err(|error| error.to_string())?;
    mlc_securer::check(body, package).map_err(|error| safety_report(source_file, error))
}

/// Each body owns its edits. Keep package-wide reachability after this barrier.
pub fn prepare_functions(
    functions: &mut [Function],
    package: &PackageSymbolTable,
    safe: SafeConfig,
    optimized: bool,
) {
    use rayon::prelude::*;
    if !optimized && !safe.array_bounds && !safe.divide {
        return;
    }
    let prepare = |f: &mut Function| prepare_function(f, package, safe, optimized);
    if mlc_instance::parallelism(functions.len()) > 1 {
        functions.par_iter_mut().for_each(prepare);
    } else {
        functions.iter_mut().for_each(prepare);
    }
}

fn prepare_function(
    function: &mut Function,
    package: &PackageSymbolTable,
    safe: SafeConfig,
    optimized: bool,
) {
    let (body, file) = match function {
        Function::Func(function) => (&mut function.elir, function.symbol.file_id()),
        Function::Interface(function) => (&mut function.elir, function.symbol.file_id()),
    };
    let body = Arc::make_mut(body.as_mut().expect("Pipeline validated function ELIR"));
    apply_guards(body, file, safe);
    if optimized {
        evaluation::fold_constants(body, file, package);
        mlc_optimizer::eliminate_dead_code(body, package);
    }
}

fn apply_guards(body: &mut mlc_semantic::ast::linear::LinearBody, file: FileId, safe: SafeConfig) {
    body.guard_divide = safe.divide;
    body.source_file = Some(file);
    if safe.array_bounds {
        mlc_securer::inject_array_checks(body);
    }
}

pub(crate) fn check_globals(
    package: &PackageSymbolTable,
    file: FileId,
    source_file: &Path,
) -> Result<(), Report> {
    if let Some(symbols) = package.file(file)
        && let Ok(initializers) = &symbols.global_initializers
    {
        mlc_securer::check_globals(initializers, package)
            .map_err(|error| safety_report(source_file, error))?;
    }
    Ok(())
}

pub fn prepare_globals(package: &mut PackageSymbolTable, file: FileId, safe: SafeConfig) {
    if let Some(symbols) = package.file_mut(file)
        && let Ok(initializers) = &mut symbols.global_initializers
    {
        apply_guards(&mut initializers.body, file, safe);
    }
}

pub(crate) fn safety_report(source_file: &Path, error: mlc_securer::SafetyError) -> Report {
    let source = Arc::<str>::from(std::fs::read_to_string(source_file).unwrap_or_default());
    Report::new(vec![Diagnostic::error(error.to_string()).at(
        source_file.to_string_lossy(),
        source,
        error.span.start..error.span.end,
    )])
}
