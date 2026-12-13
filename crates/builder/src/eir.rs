//! Final EIR passes shared by the normal backend and native CTFE.
use crate::project::SafeConfig;
use mlc_core::ast::{Function, config::FileId, symbols::PackageSymbolTable};
use mlc_diagnostic::{Diagnostic, Report};
use std::{path::Path, rc::Rc, sync::Arc};

pub fn check_function(
    function: &Function,
    package: &PackageSymbolTable,
    safe: SafeConfig,
    source_file: &Path,
) -> Result<(), Report> {
    let (result, params, receiver) = match function {
        Function::Func(function) => {
            let symbol = package.get_function(function.symbol, false);
            (symbol.ret_type, symbol.params.as_slice(), None)
        }
        Function::Interface(function) => {
            let symbol = package.get_interface(function.symbol, false);
            (
                symbol.ret_type,
                symbol.params.as_slice(),
                symbol.receiver_type,
            )
        }
    };
    let body = function.eir().map_err(|error| error.to_string())?;
    mlc_securer::check(body, safe, result, params, receiver, package)
        .map_err(|error| safety_report(source_file, error))
}

pub fn finalize_function(
    function: &mut Function,
    package: &PackageSymbolTable,
    safe: SafeConfig,
    optimized: bool,
    source_file: &Path,
) -> Result<(), Report> {
    check_function(function, package, safe, source_file)?;
    if !optimized && !safe.division_by_zero && !safe.array_bounds && !safe.integer_overflow {
        return Ok(());
    }
    let (body, file) = match function {
        Function::Func(function) => (&mut function.eir, function.symbol.file_id()),
        Function::Interface(function) => (&mut function.eir, function.symbol.file_id()),
    };
    let body = Rc::make_mut(body.as_mut().map_err(|error| error.to_string())?);
    if optimized {
        mlc_optimizer::eliminate_dead_code(body, package);
    }
    apply_guards(body, file, safe);
    Ok(())
}

fn apply_guards(body: &mut mlc_core::ast::linear::LinearBody, file: FileId, safe: SafeConfig) {
    body.source_file = Some(file);
    body.check_integer_overflow = safe.integer_overflow;
    if safe.division_by_zero {
        mlc_securer::inject_division_checks(body);
    }
    if safe.array_bounds {
        mlc_securer::inject_array_checks(body);
    }
}

pub fn check_globals(
    package: &PackageSymbolTable,
    file: FileId,
    safe: SafeConfig,
    source_file: &Path,
) -> Result<(), Report> {
    if let Some(symbols) = package.file(file)
        && let Ok(initializers) = &symbols.global_initializers
    {
        mlc_securer::check_globals(initializers, safe, package)
            .map_err(|error| safety_report(source_file, error))?;
    }
    Ok(())
}

pub fn finalize_globals(
    package: &mut PackageSymbolTable,
    file: FileId,
    safe: SafeConfig,
    source_file: &Path,
) -> Result<(), Report> {
    check_globals(package, file, safe, source_file)?;
    if let Some(symbols) = package.file_mut(file)
        && let Ok(initializers) = &mut symbols.global_initializers
    {
        apply_guards(&mut initializers.body, file, safe);
    }
    Ok(())
}

pub(crate) fn safety_report(source_file: &Path, error: mlc_securer::SafetyError) -> Report {
    let source = Arc::<str>::from(std::fs::read_to_string(source_file).unwrap_or_default());
    Report::new(vec![Diagnostic::error(error.to_string()).at(
        source_file.to_string_lossy(),
        source,
        error.span.start..error.span.end,
    )])
}
