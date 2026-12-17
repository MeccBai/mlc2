use super::{FuncAttribute, UnitAttribute};
use crate::ast::symbols::Resolution;
use crate::ast::{Config, TypeIndex, symbols::SymbolTable, types::CompileType};
use crate::diagnostic::error::{CAbiError, CompileError, IllegalUseError};
use crate::lexer::Span;
use std::collections::{HashMap, HashSet};

pub(crate) fn reject(config: &mut Config, error: CAbiError, span: Span) {
    config.submit_error(CompileError::IllegalUse(IllegalUseError::CAbi(error)), span);
}

pub(crate) fn callable(
    config: &mut Config,
    attributes: &HashSet<FuncAttribute>,
    generic: bool,
    span: Span,
) {
    if generic && attributes.iter().any(FuncAttribute::uses_c_abi) {
        reject(config, CAbiError::GenericFunction, span);
    }
}

pub(crate) fn unit_origin(
    owner: TypeIndex,
    symbols: &dyn Resolution,
) -> Option<(crate::ast::config::FileId, &str)> {
    if owner.is_empty() {
        return None;
    }
    let CompileType::Unit(unit) = symbols.get_type(owner).unqualified(symbols) else {
        return None;
    };
    if unit.variant.is_some() {
        return None;
    }
    Some(match &unit.application {
        Some(application) => (application.template.file_id(), &application.template_name),
        None => (
            symbols
                .declaration_file(&unit.name)
                .unwrap_or(owner.file_id()),
            &unit.name,
        ),
    })
}

pub(crate) fn operator(
    config: &mut Config,
    symbols: &dyn Resolution,
    owner: TypeIndex,
    params: &[(TypeIndex, String)],
    returns: Option<TypeIndex>,
    operator: &mlc_syntax::operators::Operator,
    public: bool,
    has_self: bool,
    mutable: bool,
    span: Span,
) -> bool {
    let Some((file, _)) = unit_origin(owner, symbols) else {
        super::invalid_operator(config, span, "expected a Unit receiver");
        return false;
    };
    let CompileType::Unit(unit) = symbols.get_type(owner).unqualified(symbols) else {
        unreachable!("validated Unit owner");
    };
    let reason = if file != config.file_id() {
        Some("declare the method in the Unit's defining module")
    } else if !public || !has_self {
        Some("the method must be public and take self")
    } else if !mutable && matches!(operator, mlc_syntax::operators::Operator::IndexMut) {
        Some("IndexMut requires mut self")
    } else if mutable && !matches!(operator, mlc_syntax::operators::Operator::IndexMut) {
        Some("the method must take read-only self")
    } else if unit
        .application
        .as_ref()
        .is_some_and(|application| application.concrete)
    {
        Some("overloads apply to the whole generic Unit")
    } else if matches!(
        operator,
        mlc_syntax::operators::Operator::Index | mlc_syntax::operators::Operator::IndexMut
    ) {
        if !matches!(params, [(ty, _)] if !ty.is_empty() && ty.is_integer(symbols)) {
            Some("Index requires one integer index followed by optional env parameters")
        } else if returns.is_none() {
            Some("Index must return a value")
        } else {
            None
        }
    } else if !matches!(params, [(ty, _)] if !ty.is_empty() && rhs_base(*ty, symbols).is_some_and(|base| owner.type_check(false, &base, symbols)))
    {
        Some("expected one other operand of the same Unit type")
    } else if !returns.is_some_and(|ty| {
        if operator.changes_binary_result_type() {
            ty.type_check(
                false,
                &symbols.get_base(crate::ast::types::base_type::DataType::Boolean, 1, false),
                symbols,
            )
        } else {
            owner.type_check(false, &ty, symbols)
        }
    }) {
        Some(if operator.changes_binary_result_type() {
            "comparison overloads must return bool"
        } else {
            "arithmetic overloads must return the receiver Unit type"
        })
    } else {
        None
    };
    if let Some(reason) = reason {
        super::invalid_operator(config, span, reason);
        return false;
    }
    unit.exported
}

pub(crate) fn rhs_base(ty: TypeIndex, symbols: &dyn Resolution) -> Option<TypeIndex> {
    match symbols.get_type(ty).unqualified(symbols) {
        CompileType::Ref(reference)
            if reference.level == 1 && !reference.ownership && !reference.mut_base =>
        {
            Some(reference.base)
        }
        CompileType::Unit(_) => Some(ty),
        _ => None,
    }
}

pub(crate) fn parameters(
    config: &mut Config,
    attributes: &HashSet<FuncAttribute>,
    params: &[(TypeIndex, String)],
    symbols: &dyn Resolution,
    span: Span,
) {
    if config.is_poisoned() || !attributes.iter().any(FuncAttribute::uses_c_abi) {
        return;
    }
    if params
        .iter()
        .any(|(ty, _)| contains_non_c_unit(*ty, symbols, &mut HashSet::new()))
    {
        reject(config, CAbiError::NonCAbiUnitParameter, span);
    }
}

fn contains_non_c_unit(
    ty: TypeIndex,
    symbols: &dyn Resolution,
    visited: &mut HashSet<TypeIndex>,
) -> bool {
    if ty.is_empty() || !visited.insert(ty) {
        return false;
    }
    match symbols.get_type(ty).unqualified(symbols) {
        CompileType::Unit(unit) => !unit.attributes.contains(&UnitAttribute::Cabi),
        CompileType::Ref(reference) => contains_non_c_unit(reference.base, symbols, visited),
        CompileType::List(list) => contains_non_c_unit(list.element_type, symbols, visited),
        _ => false,
    }
}
