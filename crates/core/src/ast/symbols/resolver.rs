//! Semantic queries shared by expression checking, inference and iteration.
pub(in crate::ast) use super::type_resolution::{generic_unit, resolve_type};
use crate::ast::{
    arena::InterfaceIndex,
    config::Config,
    symbol_name::SymbolName,
    symbols::{self, Resolution},
    types,
};
use crate::diagnostic::error::{CompileError, IllegalUseError, ResolveError};

pub(in crate::ast) fn interface_accessible(
    config: &Config,
    symbols: &dyn Resolution,
    index: InterfaceIndex,
    generic: bool,
    receiver: bool,
) -> bool {
    interface_accessible_from(config.file_id(), symbols, index, generic, receiver)
}

pub(in crate::ast) fn interface_accessible_from(
    file: crate::ast::config::FileId,
    symbols: &dyn Resolution,
    index: InterfaceIndex,
    generic: bool,
    receiver: bool,
) -> bool {
    let method = symbols.get_interface(index, generic);
    (index.file_id() == file || (method.exported && symbols.imports_file(index.file_id())))
        && (!method.receiver.present() || receiver || method.public)
}

/// An imported template can only rely on a caller's exported method when
/// that operation is guaranteed by the proven bound, including every OR arm.
pub(in crate::ast) fn guaranteed(
    context: Option<&symbols::StatementContext>,
    symbols: &dyn Resolution,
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

pub(in crate::ast) fn associated_candidate(
    owner_type: crate::ast::TypeIndex,
    name: &str,
    symbols: &dyn Resolution,
) -> Option<(InterfaceIndex, bool)> {
    let interface_name = SymbolName::callable(Some(&owner_type.format(symbols)), name);
    symbols
        .associated_interface(owner_type, &interface_name)
        .map(|index| (index, false))
        .or_else(|| {
            let types::CompileType::Unit(unit) = symbols.get_type(owner_type).unqualified(symbols)
            else {
                return None;
            };
            let app = unit.application.as_ref()?;
            symbols
                .generic_associated(app.template, name)
                .map(|index| (index, true))
        })
        .or_else(|| {
            symbols
                .local()
                .generics
                .interfaces
                .get_by_name(&interface_name)
                .map(|index| (index, true))
        })
        .or_else(|| {
            symbols
                .table(owner_type.file_id())
                .generics
                .interfaces
                .get_by_name(&interface_name)
                .map(|index| (index, true))
        })
        .or_else(|| match symbols.lookup_export(&interface_name) {
            Some(crate::ast::symbols::ExportSymbol::Interface {
                index,
                generic: true,
            }) => Some((index, true)),
            _ => None,
        })
}

pub(in crate::ast) fn variable(
    config: &mut Config,
    path: &crate::parser::out::TempPath,
    symbols: &dyn Resolution,
    context: Option<&crate::ast::symbols::StatementContext>,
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

pub(in crate::ast) fn enum_constant(
    config: &mut Config,
    path: &crate::parser::out::TempPath,
    symbols: &dyn Resolution,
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
