//! Semantic queries shared by expression checking, inference and iteration.
pub use super::type_resolution::generic_unit;
use crate::ast::ops::*;
use crate::ast::{
    arena::InterfaceIndex,
    config::Config,
    symbol_name::SymbolName,
    symbols::{self, SymbolLookup},
    types,
};
use crate::diagnostic::error::{CompileError, IllegalUseError, ResolveError};
use mlc_symbols::interface::Lookup;

pub fn interface_accessible(
    config: &Config,
    symbols: &dyn SymbolLookup,
    index: InterfaceIndex,
    generic: bool,
    receiver: bool,
) -> bool {
    interface_accessible_from(config.file_id(), symbols, index, generic, receiver)
}

pub fn interface_accessible_from(
    file: crate::ast::config::FileId,
    symbols: &dyn SymbolLookup,
    index: InterfaceIndex,
    generic: bool,
    receiver: bool,
) -> bool {
    mlc_symbols::interface::accessible(
        symbols.get_interface(index, generic),
        file,
        index.file_id(),
        |owner| symbols.imports_file(owner),
        receiver,
    )
}

/// An imported template can only rely on a caller's exported method when
/// that operation is guaranteed by the proven bound, including every OR arm.
pub fn guaranteed(
    context: Option<&dyn symbols::StatementView>,
    symbols: &dyn SymbolLookup,
    owner: crate::ast::TypeIndex,
    index: InterfaceIndex,
    generic: bool,
) -> bool {
    let Some(context) = context else { return false };
    let method = symbols.get_interface(index, generic);
    if !method.public || !method.exported {
        return false;
    }
    context.type_bindings().iter().any(|(name, ty)| {
        if ty.is_empty() || !owner.type_check(false, ty, symbols) {
            return false;
        }
        let Some(bound) = context
            .generic_parameter(name)
            .and_then(|p| symbols.get_generic(p).bound.as_ref())
        else {
            return false;
        };
        let Some(summary) = crate::ast::constraints::declaration(bound.id, symbols)
            .summary
            .as_ref()
        else {
            return false;
        };
        method.attributes.iter().any(|attr| {
            let crate::ast::attribute::FuncAttribute::Operator(op) = attr else {
                return false;
            };
            summary.operator(op)
                || (op.is_call()
                    && [
                        mlc_syntax::operators::Operator::Call,
                        mlc_syntax::operators::Operator::CallMut,
                        mlc_syntax::operators::Operator::CallOnce,
                    ]
                    .iter()
                    .any(|tag| summary.operator(tag)))
        }) || summary.method(method.name.rsplit("::").next().unwrap())
    })
}

pub fn missing_method(
    config: &Config,
    symbols: &dyn symbols::Resolution,
    owner: crate::ast::TypeIndex,
    name: &str,
    on_self: bool,
) -> ResolveError {
    if let types::CompileType::Ref(r) = symbols.get_type(owner).unqualified(symbols)
        && r.level == 1
        && let Some((index, generic)) =
            associated_candidate(r.base.unqualified_index(symbols), name, symbols)
        && symbols.get_interface(index, generic).has_receiver
        && interface_accessible(config, symbols, index, generic, on_self)
    {
        return ResolveError::ReferenceMethod { name: name.into() };
    }
    ResolveError::UnknownInterface
}

pub fn associated_candidate(
    owner_type: crate::ast::TypeIndex,
    name: &str,
    symbols: &dyn SymbolLookup,
) -> Option<(InterfaceIndex, bool)> {
    let interface_name = SymbolName::callable(Some(&owner_type.format(symbols)), name);
    mlc_symbols::resolution::interfaces(symbols).candidate(
        &interface_name,
        owner_type.file_id(),
        symbols.associated_interface(owner_type, &interface_name),
        || {
            let types::CompileType::Unit(unit) = symbols.get_type(owner_type).unqualified(symbols)
            else {
                return None;
            };
            symbols.generic_associated(unit.application.as_ref()?.template, name)
        },
    )
}

pub fn variable(
    config: &mut Config,
    path: &crate::parser::out::TempPath,
    symbols: &dyn SymbolLookup,
    context: Option<&dyn crate::ast::symbols::StatementView>,
    span: crate::parser::out::Span,
) -> Result<std::sync::Arc<crate::ast::statement::Binding>, ()> {
    use crate::ast::symbols::PathSymbol;
    let error = match symbols.resolve_path(config, path, context) {
        Some(PathSymbol::Variable(variable)) => {
            if variable.is_poisoned() {
                config.propagate_poison();
                return Err(());
            }
            variable.usage.increment();
            return Ok(variable);
        }
        Some(PathSymbol::EnumValue(_)) => {
            CompileError::IllegalUse(IllegalUseError::EnumValueRequiresPrefix)
        }
        Some(PathSymbol::GenericParameter(_)) => {
            CompileError::IllegalUse(IllegalUseError::TypeUsedAsValue)
        }
        Some(PathSymbol::Interface { .. } | PathSymbol::Function { .. }) => {
            CompileError::IllegalUse(IllegalUseError::UnsupportedSymbolValue)
        }
        None => CompileError::Resolve(ResolveError::UnknownVariable),
    };
    config.submit_error(error, span);
    Err(())
}

pub fn enum_constant(
    config: &mut Config,
    path: &crate::parser::out::TempPath,
    symbols: &dyn SymbolLookup,
    span: crate::parser::out::Span,
) -> Option<(crate::ast::TypeIndex, crate::ast::linear::ConstantData)> {
    let value = match symbols.enum_value(config, path) {
        Ok(value) => value,
        Err(error) => {
            config.submit_error(CompileError::Resolve(error), span);
            return None;
        }
    };
    let types::CompileType::Enum(enumeration) =
        symbols.get_type(value.enum_type).unqualified(symbols)
    else {
        unreachable!("enum lookup returned a non-enum type");
    };
    match enumeration.values.get(value.value) {
        Some(initializer) => Some((value.enum_type, initializer.clone())),
        None => {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::InvalidBuiltinArgument {
                    name: "enum value is not initialized".into(),
                }),
                span,
            );
            None
        }
    }
}
