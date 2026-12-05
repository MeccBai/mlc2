use super::{CompileType, TypeIndex, UnitType};
use crate::ast::{Config, symbols::Resolution};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::Span;

/// The first private named type exposed by a type expression.
/// Generic parameters receive their concrete types at instantiation.
pub(crate) fn private_type(ty: TypeIndex, types: &dyn Resolution) -> Option<String> {
    if ty.is_empty() {
        return None; // A variadic signature marker does not denote a type.
    }
    match types.get_type(ty).unqualified() {
        CompileType::Unit(unit) => {
            if let Some(application) = &unit.application {
                let declaration = types.get_generic_unit(application.template);
                if !declaration.exported {
                    return Some(declaration.name.clone());
                }
                return application
                    .arguments
                    .iter()
                    .find_map(|ty| private_type(*ty, types));
            }
            (!unit.exported).then(|| unit.name.clone())
        }
        CompileType::Enum(enumeration) if !enumeration.exported => Some(enumeration.name.clone()),
        CompileType::Ref(reference) => private_type(reference.base, types),
        CompileType::List(list) => private_type(list.element_type(), types),
        CompileType::Function(function) => function
            .params
            .iter()
            .copied()
            .chain(function.returns)
            .find_map(|ty| private_type(ty, types)),
        _ => None,
    }
}

pub(crate) fn check_exported_types(
    config: &mut Config,
    types: &dyn Resolution,
    exposed: impl IntoIterator<Item = TypeIndex>,
    span: Span,
) {
    if let Some(name) = exposed.into_iter().find_map(|ty| private_type(ty, types)) {
        config.submit_error(
            CompileError::IllegalUse(IllegalUseError::PrivateTypeInExport { name }),
            span,
        );
    }
}

pub(crate) fn check_unit(config: &mut Config, types: &dyn Resolution, unit: &UnitType, span: Span) {
    if unit.exported && unit.variant.is_none() {
        check_exported_types(
            config,
            types,
            unit.members.iter().map(|member| member.member_type),
            span,
        );
    }
}
