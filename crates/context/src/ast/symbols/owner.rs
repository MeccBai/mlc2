//! Instantiate under the definition's namespace and import permissions.
use super::Resolution;
use crate::ast::config::{Config, FileId};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::Span;

/// Run within an existing owner scope, without access to implementations
/// supplied by the instantiating module. Check names before resolving bounds.
pub fn definition_site<R>(
    symbols: &mut dyn Resolution,
    arguments: impl IntoIterator<Item = crate::ast::TypeIndex>,
    work: impl FnOnce(&mut dyn Resolution) -> R,
) -> Result<R, String> {
    let owner = symbols.current_symbols().file_id();
    for ty in arguments {
        if let Some(name) =
            crate::ast::types::visibility::unavailable_type(ty, symbols, &|name, _, _| {
                symbols.visible_type_name(owner, name).is_some()
            })
        {
            return Err(name);
        }
    }
    let previous = symbols.select_definition_site();
    let result = work(symbols);
    if let Some(previous) = previous {
        symbols.restore_scope(previous);
    }
    Ok(result)
}

pub fn in_owner<R>(
    config: &mut Config,
    symbols: &mut dyn Resolution,
    owner: FileId,
    exported: bool,
    span: Span,
    work: impl FnOnce(&mut Config, &mut dyn Resolution) -> R,
) -> Option<R> {
    if config.is_poisoned() {
        return None;
    }
    if symbols.current_symbols().file_id() == owner {
        return Some(work(config, symbols));
    }
    if !exported {
        config.submit_error(
            CompileError::IllegalUse(IllegalUseError::PrivateInstantiation),
            span,
        );
        return None;
    }
    let Some(mut definition) = symbols.file_config(owner) else {
        config.submit_error(
            CompileError::IllegalUse(IllegalUseError::InvalidExportTable),
            span,
        );
        return None;
    };
    let Some(previous) = symbols.select_file(owner) else {
        config.submit_error(
            CompileError::IllegalUse(IllegalUseError::InvalidExportTable),
            span,
        );
        return None;
    };
    let site = config.request_site(span);
    definition.set_request_site(site.clone());
    let result = work(&mut definition, symbols);
    symbols.restore_scope(previous);
    // The template spans refer to another source. Report at the instantiation
    // site rather than handing a foreign span to the caller's diagnostic printer.
    if let Some((error, trace)) = definition.error_handle().first_trace() {
        config.submit_instance_error(error, site, trace);
        None
    } else {
        Some(result)
    }
}
