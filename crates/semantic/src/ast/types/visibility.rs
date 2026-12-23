use super::{CompileType, TypeIndex, UnitType};
use crate::ast::config::FileId;
use crate::ast::ops::*;
use crate::ast::symbols::SymbolLookup;
use crate::ast::{Config, symbols::Resolution};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::Span;

/// The first private named type exposed by a type expression.
/// Generic parameters receive their concrete types at instantiation.
pub(crate) fn private_type(
    ty: TypeIndex,
    types: &dyn SymbolLookup,
    viewer: Option<crate::ast::config::FileId>,
) -> Option<String> {
    unavailable_type(ty, types, &|_, file, exported| {
        exported || viewer == Some(file)
    })
}

pub(crate) fn unavailable_type(
    ty: TypeIndex,
    types: &dyn SymbolLookup,
    available: &dyn Fn(&str, FileId, bool) -> bool,
) -> Option<String> {
    if ty.is_empty() {
        return None; // A variadic signature marker does not denote a type.
    }
    let ty = ty.unqualified_index(types);
    let owner = |name: &str| types.declaration_file(name).unwrap_or(ty.file_id());
    let nested = |ty| unavailable_type(ty, types, available);
    match types.get_type(ty).unqualified(types) {
        CompileType::TypePack(items) => items.iter().copied().find_map(nested),
        CompileType::Unit(unit) => {
            if let Some(application) = &unit.application {
                let declaration = types.get_generic_unit(application.template);
                if !available(
                    &declaration.name,
                    application.template.file_id(),
                    declaration.exported,
                ) {
                    return Some(declaration.name.clone());
                }
                return application.arguments.iter().find_map(|ty| nested(*ty));
            }
            (!available(&unit.name, owner(&unit.name), unit.exported)).then(|| unit.name.clone())
        }
        CompileType::Enum(enumeration)
            if !available(
                &enumeration.name,
                owner(&enumeration.name),
                enumeration.exported,
            ) =>
        {
            Some(enumeration.name.clone())
        }
        CompileType::Ref(reference) => nested(reference.base),
        CompileType::List(list) => nested(list.element_type()),
        CompileType::Function(function) => function
            .params
            .iter()
            .copied()
            .chain(function.returns)
            .find_map(nested),
        _ => None,
    }
}

pub(crate) fn check_exported_types(
    config: &mut Config,
    types: &dyn SymbolLookup,
    exposed: impl IntoIterator<Item = TypeIndex>,
    span: Span,
) {
    if let Some(name) = exposed
        .into_iter()
        .find_map(|ty| private_type(ty, types, None))
    {
        config.submit_error(
            CompileError::IllegalUse(IllegalUseError::PrivateTypeInExport { name }),
            span,
        );
    }
}

pub(crate) fn check_unit(
    config: &mut Config,
    types: &dyn SymbolLookup,
    unit: &UnitType,
    span: Span,
) {
    if unit.exported && unit.variant.is_none() {
        check_exported_types(
            config,
            types,
            unit.members
                .iter()
                .chain(unit.aliases.iter().filter(|alias| alias.public))
                .map(|member| member.member_type),
            span,
        );
    }
}
