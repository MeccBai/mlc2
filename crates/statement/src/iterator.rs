use super::{Binding, ForStatement, Statement};
use crate::ast::ops::*;
use crate::ast::symbols::SymbolLookup;
use crate::ast::symbols::{StatementScope, StatementView};
use crate::ast::{
    TypeIndex,
    config::Config,
    linear::{Callee, ExprResult, OperandInput, OperandSource, build, operands::transfer},
    symbols::{
        Resolution, SupperScopeType,
        resolver::{associated_candidate, interface_accessible},
    },
    types::{CompileType, base_type::DataType},
};
use crate::infer::operator_type;
use mlc_diagnostic::error::{CompileError, IllegalUseError};
use mlc_syntax::operators::Operator;
use mlc_syntax::parser::out::{Span, Spanned, TempForBinding};
use std::sync::Arc;

impl super::StatementBuilder {
    pub fn create_for<B: super::StatementBody>(
        config: &mut Config,
        binding: Spanned<String>,
        mode: TempForBinding,
        iterator: mlc_expression::Input<'_>,
        scope: B,
        symbols: &mut dyn Resolution,
        context: Option<&dyn StatementView>,
    ) -> Statement {
        let span = iterator.1;
        let iterator = match build::resolve(config, iterator, symbols, context) {
            Ok(iterator) => iterator,
            Err(error) => return Statement::LoweringError(error),
        };
        // Resolve methods on the loop's own binding. Dropping the outer val
        // qualifier does not change the pointee mutability of a borrowed iterator.
        let ty = iterator.ty.with_immutability(false, symbols);
        let Some((owner, borrowed)) = iterator_owner(ty, symbols) else {
            return invalid_iterator(config, mode, "a mutable iterator is required", span);
        };
        let iterator_init =
            build::prepare(config, iterator, ty, span, symbols).map(|(input, _)| input);
        let iterator = Arc::new(Binding {
            constant: Default::default(),
            usage: 3.into(),
            declaration_span: span,
            name: format!("$for.{}.{}", binding.0, binding.1.start),
            var_type: ty,
        });
        let mut calls = Vec::new();
        let mut methods = Vec::new();
        let accessor = match mode {
            TempForBinding::Value => ("get_value", true),
            TempForBinding::Ref => ("get_ref", false),
            TempForBinding::MutRef => ("get_mut", true),
        };
        let protocol = [accessor, ("has_next", false), ("to_next", true)];
        for (name, mutable_self) in protocol {
            let Some((index, generic)) = associated_candidate(owner, name, symbols) else {
                let reason = if name == "get_value" {
                    "missing get_value($mut self) -> T".into()
                } else {
                    format!("{name}: missing iterator method")
                };
                return invalid_iterator(config, mode, &reason, span);
            };
            if !interface_accessible(config, symbols, index, generic, false) {
                return invalid_iterator(
                    config,
                    mode,
                    &format!("{name}: iterator method is not accessible"),
                    span,
                );
            }
            let operator = if mutable_self {
                Operator::MutOf
            } else {
                Operator::AddressOf
            };
            let symbol = symbols.get_interface(index, generic);
            if !symbol.has_receiver
                || symbol.receiver_kind(symbols).owned()
                || !symbol.explicit_params().is_empty()
            {
                return invalid_iterator(config, mode, &format!("{name}: invalid signature"), span);
            }
            let variable = OperandSource::Result {
                value: ExprResult::Variable {
                    id: iterator.as_ref().into(),
                    span,
                },
                span,
            };
            let (source, actual) = if borrowed {
                (variable, ty)
            } else {
                let ty = operator_type(&operator, ty, symbols).ty;
                (
                    OperandSource::Unary {
                        op: operator,
                        input: Box::new(variable),
                        ty,
                        span,
                    },
                    ty,
                )
            };
            let index = if generic {
                match build::infer_interface(
                    config,
                    index,
                    vec![],
                    std::iter::once(actual),
                    span,
                    symbols,
                    context,
                ) {
                    Ok(instance) => instance,
                    Err(error) => return Statement::LoweringError(error),
                }
            } else {
                index
            };
            methods.push(index);
            let symbol = symbols.get_interface_regular(index);
            if generic
                && let Some(expected) = symbol.receiver_type()
                && !expected.type_check(false, &actual, symbols)
            {
                config.submit_error(
                    CompileError::IllegalUse(IllegalUseError::TypeMismatched {
                        expected: expected.format(symbols),
                        found: actual.format(symbols),
                    }),
                    span,
                );
                return Statement::Poison;
            }
            let result_type = symbol.ret_type;
            let target = symbol.receiver_type();
            let receiver = OperandInput {
                transfer: transfer(&source, actual, target, symbols),
                source,
                target,
            };
            calls.push((
                OperandSource::Call {
                    result_type,
                    callee: Callee::Interface(index),
                    pipeline: false,
                    values: vec![receiver],
                    span,
                },
                result_type,
            ));
        }
        let [(value, returned), (condition, _), (advance, _)]: [_; 3] =
            calls.try_into().expect("three iterator methods");
        let returned = returned.unwrap_or_else(TypeIndex::empty);
        let element_type = match mode {
            TempForBinding::Value if !returned.is_empty() => returned,
            TempForBinding::Value => {
                return invalid_iterator(config, mode, "missing get_value($mut self) -> T", span);
            }
            _ => {
                if returned.is_empty()
                    || !matches!(
                        symbols.get_type(returned).unqualified(symbols),
                        CompileType::Ref(reference) if !reference.ownership
                    )
                {
                    return invalid_iterator(
                        config,
                        mode,
                        if mode == TempForBinding::MutRef {
                            "get_mut($mut self) must return $mut T"
                        } else {
                            "get_ref($self) must return $T"
                        },
                        span,
                    );
                }
                let base = returned.deref(symbols).expect("non-owning reference");
                base.make_ref(symbols, mode == TempForBinding::MutRef)
            }
        };
        let boolean = symbols.get_base(DataType::Boolean, 8, true);
        for (((name, mutable_self), index), returned) in
            protocol
                .into_iter()
                .zip(methods)
                .zip([Some(element_type), Some(boolean), None])
        {
            let method = symbols.get_interface_regular(index);
            if !method.public {
                return invalid_iterator(
                    config,
                    mode,
                    &format!("{name}: iterator method is not public"),
                    span,
                );
            }
            if method.receiver_kind(symbols).mutable() != mutable_self {
                return invalid_iterator(
                    config,
                    mode,
                    &format!("{name}: receiver mutability does not match the requirement"),
                    span,
                );
            }
            let matches_return = match (returned, method.ret_type) {
                (Some(expected), Some(actual)) => expected.type_check(false, &actual, symbols),
                (None, None) => true,
                _ => false,
            };
            if !matches_return {
                let format_type = |ty: Option<TypeIndex>| {
                    ty.map(|ty| ty.format(symbols))
                        .unwrap_or_else(|| "void".into())
                };
                let reason = format!(
                    "return type must be {}, but found {}",
                    format_type(returned),
                    format_type(method.ret_type),
                );
                return invalid_iterator(config, mode, &format!("{name}: {reason}"), span);
            }
        }
        let target = Some(element_type);
        let element_init = Ok(OperandInput {
            transfer: transfer(&value, returned, target, symbols),
            source: value,
            target,
        });
        let element = Arc::new(Binding {
            constant: Default::default(),
            usage: Default::default(),
            declaration_span: binding.1,
            name: binding.0,
            var_type: element_type,
        });
        let mut child = super::control::child_context(context, SupperScopeType::For);
        if !child.declare(config, element.clone(), binding.1) {
            return Statement::Poison;
        }
        let mut stmts = vec![Self::declare_operand(element, element_init)];
        stmts.extend(scope.lower(config, symbols, &mut child));
        let execution = Statement::Evaluate(OperandInput {
            source: advance,
            target: None,
            transfer: None,
        });
        let condition = OperandInput {
            source: condition,
            target: None,
            transfer: None,
        };
        Statement::ForBlock(ForStatement {
            init: Some(Box::new(Self::declare_operand(iterator, iterator_init))),
            condition,
            execution: Some(Box::new(execution)),
            stmts,
        })
    }
}

fn iterator_owner(ty: TypeIndex, symbols: &dyn SymbolLookup) -> Option<(TypeIndex, bool)> {
    if ty.is_empty() {
        return None;
    }
    match symbols.get_type(ty).unqualified(symbols) {
        CompileType::Ref(reference) if reference.level == 1 && reference.mut_base => {
            Some((reference.base, true))
        }
        CompileType::Ref(_) => None,
        _ => Some((ty, false)),
    }
}

fn invalid_iterator(
    config: &mut Config,
    mode: TempForBinding,
    reason: &str,
    span: Span,
) -> Statement {
    let requirement = match mode {
        TempForBinding::Value => "IterValue<T>",
        TempForBinding::Ref => "IterRef<T>",
        TempForBinding::MutRef => "IterMut<T>",
    };
    config.submit_error(
        CompileError::IllegalUse(IllegalUseError::InvalidIterator {
            requirement,
            reason: reason.into(),
        }),
        span,
    );
    Statement::Poison
}
