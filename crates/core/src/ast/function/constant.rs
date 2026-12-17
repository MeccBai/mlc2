use super::FuncBody;
use crate::ast::{
    Config, TypeIndex,
    linear::{Callee, LinearBody},
    symbols::Resolution,
    types::CompileType,
};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::Span;
use std::collections::HashSet;

fn pointers(ty: TypeIndex, symbols: &dyn Resolution, seen: &mut HashSet<TypeIndex>) -> bool {
    if ty.is_empty() || !seen.insert(ty) {
        return false;
    }
    match symbols.get_type(ty).unqualified(symbols) {
        CompileType::Ref(_) | CompileType::Function(_) => true,
        CompileType::Enum(e) => pointers(e.underlying, symbols, seen),
        CompileType::List(list) => pointers(list.element_type(), symbols, seen),
        CompileType::Unit(unit) => {
            unit.members
                .iter()
                .any(|m| pointers(m.member_type, symbols, seen))
                || unit.variant.as_ref().is_some_and(|variant| {
                    variant
                        .candidates
                        .iter()
                        .any(|ty| pointers(*ty, symbols, seen))
                })
        }
        _ => false,
    }
}
type Failure = (String, Span);

pub(in crate::ast) fn validate_boundary(
    owner: crate::ast::config::FileId,
    symbol: &super::FuncSymbol,
    symbols: &dyn Resolution,
    span: Span,
) -> Result<(), Failure> {
    if let Some((ty, name)) = symbol
        .params
        .iter()
        .find(|(ty, _)| pointers(*ty, symbols, &mut HashSet::new()))
    {
        return Err((
            format!(
                "const function input parameter {name} cannot contain pointers when called outside a const function: {}",
                ty.format(symbols)
            ),
            span,
        ));
    }
    if symbol
        .ret_type
        .is_some_and(|ty| pointers(ty, symbols, &mut HashSet::new()))
    {
        return Err((
            "Constant function results cannot contain pointers".into(),
            span,
        ));
    }
    if let Some((name, types, _)) = &symbol.const_instance
        && let Some(ty) = types.iter().find_map(|ty| {
            crate::ast::types::visibility::unavailable_type(*ty, symbols, &|name, _, _| {
                symbols.visible_type_name(owner, name).is_some()
            })
        })
    {
        return Err((
            format!(
                "CTFE type argument `{ty}` is not visible in the module declaring `{name}`. Import the type or expose it through a visible alias or re-export"
            ),
            span,
        ));
    }
    Ok(())
}

fn report(result: Result<(), Failure>, config: &mut Config) -> bool {
    if let Err((reason, span)) = result {
        config.submit_error(
            CompileError::IllegalUse(IllegalUseError::ConstantEvaluation { reason }),
            span,
        );
        false
    } else {
        true
    }
}

impl FuncBody {
    #[cfg(test)]
    pub fn constant_check(&self, symbols: &dyn Resolution, config: &mut Config) -> bool {
        Self::check_constants(self.symbol, self.eir.as_deref().unwrap(), symbols, config)
    }

    pub(super) fn check_constants(
        index: crate::ast::FuncIndex,
        body: &LinearBody,
        symbols: &dyn Resolution,
        config: &mut Config,
    ) -> bool {
        use crate::ast::attribute::FuncAttribute;

        if !symbols.get_function_regular(index).constant {
            return true;
        }
        if let Some(span) = body.mutable_global_span() {
            return report(
                Err((
                    "const functions cannot access global val bindings".into(),
                    span,
                )),
                config,
            );
        }
        for call in body.calls() {
            let (callee, span) = (call.callee, call.span);
            let attributes = match callee {
                Callee::Function(index) => &symbols.get_function_regular(*index).attributes,
                Callee::Interface(index) => &symbols.get_interface_regular(*index).attributes,
                Callee::Builtin(_) => continue,
                Callee::Indirect { .. } => {
                    return report(
                        Err(("const functions cannot make indirect calls".into(), span)),
                        config,
                    );
                }
            };
            if attributes.iter().any(FuncAttribute::uses_c_abi) {
                return report(
                    Err(("const functions cannot call C functions".into(), span)),
                    config,
                );
            }
        }
        true
    }
}
