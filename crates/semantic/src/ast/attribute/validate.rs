use super::{FuncAttribute, UnitAttribute};
use crate::ast::ops::*;
use crate::ast::symbols::Resolution;
use crate::ast::symbols::SymbolLookup;
use crate::ast::{Config, TypeIndex, symbols::SymbolTable, types::CompileType};
use crate::diagnostic::error::{CAbiError, CompileError, IllegalUseError};
use crate::lexer::Span;
use mlc_syntax::operators::Operator;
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
    symbols: &dyn SymbolLookup,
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
    symbols: &dyn SymbolLookup,
    owner: TypeIndex,
    params: &[(TypeIndex, String)],
    returns: Option<TypeIndex>,
    operator: &mlc_syntax::operators::Operator,
    public: bool,
    receiver: crate::parser::out::ReceiverKind,
    span: Span,
) -> bool {
    let Some((file, _)) = unit_origin(owner, symbols) else {
        super::invalid_operator(config, span, "expected a Unit receiver");
        return false;
    };
    let CompileType::Unit(unit) = symbols.get_type(owner).unqualified(symbols) else {
        unreachable!("validated Unit owner");
    };
    use crate::parser::out::ReceiverKind;
    let mutable = receiver.mutable();
    let reason = if file != config.file_id() {
        Some("declare the method in the Unit's defining module")
    } else if !public || !receiver.present() || (receiver.owned() && !operator.is_call()) {
        Some(if operator.is_call() {
            "call operators require a public method with a receiver"
        } else {
            "the method must be public and borrow self"
        })
    } else if *operator == Operator::Call && receiver != ReceiverKind::Shared {
        Some("Call requires $self")
    } else if *operator == Operator::CallMut && receiver != ReceiverKind::Exclusive {
        Some("CallMut requires $mut self")
    } else if *operator == Operator::CallOnce && !receiver.owned() {
        Some("CallOnce requires self or mut self")
    } else if !mutable && matches!(operator, mlc_syntax::operators::Operator::IndexMut) {
        Some("IndexMut requires $mut self")
    } else if !mutable && matches!(operator, Operator::DerefMut) {
        Some("DerefMut requires $mut self")
    } else if mutable
        && !operator.is_call()
        && !matches!(operator, Operator::IndexMut | Operator::DerefMut)
    {
        Some("the method must take $self")
    } else if unit
        .application
        .as_ref()
        .is_some_and(|application| application.concrete)
    {
        Some("overloads apply to the whole generic Unit")
    } else if operator.is_call() {
        None
    } else if matches!(operator, Operator::Dereference | Operator::DerefMut) {
        if !params.is_empty() {
            Some("Deref and DerefMut take only a receiver and optional env parameters")
        } else if !returns.is_some_and(|ty| {
            !ty.is_empty()
                && matches!(
                    symbols.get_type(ty).unqualified(symbols),
                    CompileType::Ref(r) if !r.ownership && r.mut_base == mutable
                )
        }) {
            Some(if mutable {
                "DerefMut must return $mut T"
            } else {
                "Deref must return $T"
            })
        } else {
            None
        }
    } else if matches!(operator, Operator::Index | Operator::IndexMut) {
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

pub(crate) fn rhs_base(ty: TypeIndex, symbols: &dyn SymbolLookup) -> Option<TypeIndex> {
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
    symbols: &dyn SymbolLookup,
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
    symbols: &dyn SymbolLookup,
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

/// Both overloads expose the same pointee, even when their owner type
/// parameters have different names. Check after collecting all declarations.
pub(crate) fn deref_pairs(config: &mut Config, symbols: &mut dyn Resolution) {
    let pairs: Vec<_> = symbols
        .current_symbols()
        .operators()
        .iter()
        .filter(|((_, op), _)| *op == Operator::DerefMut)
        .map(|((owner, _), methods)| {
            (
                methods[0],
                symbols
                    .current_symbols()
                    .operators()
                    .get(&(owner.clone(), Operator::Dereference))
                    .map(|v| v[0]),
            )
        })
        .collect();
    for ((index, generic), shared) in pairs {
        let write = symbols.get_interface(index, generic);
        let (span, owner, write_ty) = (write.span, write.owner, write.ret_type.unwrap());
        let Some((index, generic)) = shared else {
            super::invalid_operator(config, span, "DerefMut requires a Deref overload");
            continue;
        };
        let read = symbols.get_interface(index, generic);
        let (read_owner, names, read_ty) =
            (read.owner, read.generic_map.clone(), read.ret_type.unwrap());
        let (CompileType::Ref(r), CompileType::Ref(w)) = (
            symbols.get_type(read_ty).unqualified(symbols),
            symbols.get_type(write_ty).unqualified(symbols),
        ) else {
            unreachable!()
        };
        let (same_level, base, target) = (r.level == w.level, r.base, w.base);
        let matches = if base == target {
            true
        } else if base.is_generic(symbols) {
            let bindings = crate::infer::result_bindings(read_owner, owner, &names, symbols);
            bindings.len() == names.len()
                && base.instantiation(config, &bindings, symbols, None, span) == Some(target)
        } else {
            false
        };
        if !same_level || !matches {
            super::invalid_operator(
                config,
                span,
                "Deref and DerefMut must have the same target type",
            );
        }
    }
}
