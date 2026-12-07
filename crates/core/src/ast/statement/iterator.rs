use super::{ForStatement, Statement, Variable};
use crate::ast::{
    TypeIndex,
    config::Config,
    expression::{CompAtom, Expression, UnaryExpr, operator_type, operators::Operator},
    generic::InterfaceRequire,
    linear::{Callee, ExprResult, OperandInput, OperandSource, build, operands::transfer},
    symbols::{Resolution, StatementContext, SupperScopeType},
    types::{CompileType, base_type::DataType},
};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::{Span, Spanned, TempExpr, TempForBinding, TempScope};
use std::{cell::Cell, rc::Rc};

impl Statement {
    pub(super) fn create_for(
        config: &mut Config,
        binding: Spanned<String>,
        mode: TempForBinding,
        iterator: Spanned<TempExpr>,
        scope: TempScope,
        symbols: &mut dyn Resolution,
        context: Option<&StatementContext>,
    ) -> Self {
        let span = iterator.1;
        let iterator = match build::resolve(config, iterator, symbols, context) {
            Ok(iterator) => iterator,
            Err(error) => return Self::LoweringError(error),
        };
        let ty = iterator.ty;
        let Some((owner, borrowed)) = iterator_owner(ty, symbols) else {
            return invalid_iterator(config, mode, "a mutable iterator is required", span);
        };
        let ty = ty.with_immutability(false, symbols);
        let iterator_init =
            build::prepare(config, iterator, ty, span, symbols).map(|(input, _)| input);
        let iterator = Rc::new(Variable {
            constant: false,
            read_count: Cell::new(3),
            declaration_span: span,
            name: format!("$for.{}.{}", binding.0, binding.1.start),
            var_type: ty,
            invalid: false,
            constant_source: None,
            #[cfg(test)]
            init_val: None,
        });
        let mut calls = Vec::new();
        let mut methods = Vec::new();
        let accessor = if mode == TempForBinding::Clone {
            "get_clone"
        } else {
            "get_ref"
        };
        for (name, mutable_self) in [(accessor, false), ("has_next", false), ("to_next", true)] {
            let Some((index, generic)) = Expression::associated_candidate(owner, name, symbols)
            else {
                let reason = if name == "get_clone" {
                    "missing get_clone() -> T".into()
                } else {
                    format!("{name}: missing iterator method")
                };
                return invalid_iterator(config, mode, &reason, span);
            };
            if !Expression::interface_accessible(config, symbols, index, generic, false) {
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
            if !symbol.has_self || !symbol.params.is_empty() {
                return invalid_iterator(config, mode, &format!("{name}: invalid signature"), span);
            }
            let index = if generic {
                let receiver = if borrowed {
                    Expression::VarValueE(iterator.clone(), span)
                } else {
                    Expression::UnaryExprE(
                        UnaryExpr::checked_operator(
                            operator.clone(),
                            CompAtom::VarValueA(iterator.clone(), span),
                            ty,
                            symbols,
                        ),
                        span,
                    )
                };
                let Some(instance) = Expression::infer_interface(
                    config,
                    index,
                    std::slice::from_ref(&receiver),
                    span,
                    symbols,
                    context,
                ) else {
                    return Self::Poison;
                };
                instance
            } else {
                index
            };
            methods.push(index);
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
            let symbol = symbols.get_interface_regular(index);
            let result_type = symbol.ret_type;
            let target = symbol.receiver_type;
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
            TempForBinding::Clone if !returned.is_empty() => returned,
            TempForBinding::Clone => {
                return invalid_iterator(config, mode, "missing get_clone() -> T", span);
            }
            _ => {
                if returned.is_empty()
                    || !matches!(
                        symbols.get_type(returned).unqualified(),
                        CompileType::Ref(reference) if !reference.ownership
                            && (mode != TempForBinding::MutRef || reference.mut_base)
                    )
                {
                    return invalid_iterator(
                        config,
                        mode,
                        "get_ref() must return a compatible reference",
                        span,
                    );
                }
                let base = returned.deref(symbols).expect("non-owning reference");
                base.make_ref(symbols, mode == TempForBinding::MutRef)
            }
        };
        let boolean = symbols.get_base(DataType::Boolean, 8, true);
        for ((name, returned, mutable_self), index) in [
            (accessor, Some(returned), false),
            ("has_next", Some(boolean), false),
            ("to_next", None, true),
        ]
        .into_iter()
        .zip(methods)
        {
            let requirement = InterfaceRequire {
                name: name.into(),
                ret_type: returned,
                params: vec![],
                has_self: true,
                mutable: mutable_self,
                owner: false,
            };
            if let Some(reason) = requirement.signature_failure(index, name, symbols) {
                return invalid_iterator(config, mode, &format!("{name}: {reason}"), span);
            }
        }
        let target = Some(element_type);
        let element_init = Ok(OperandInput {
            transfer: transfer(&value, returned, target, symbols),
            source: value,
            target,
        });
        let element = Rc::new(Variable {
            constant: false,
            read_count: Default::default(),
            declaration_span: binding.1,
            name: binding.0,
            var_type: element_type,
            invalid: false,
            constant_source: None,
            #[cfg(test)]
            init_val: None,
        });
        let mut child = super::control::child_context(context, SupperScopeType::For);
        if !child.declare(config, element.clone(), binding.1) {
            return Self::Poison;
        }
        let mut stmts = vec![Self::declare_operand(element, element_init)];
        stmts.extend(Self::parse_scope(config, scope, symbols, &mut child));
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
        Self::ForBlock(ForStatement {
            init: Some(Box::new(Self::declare_operand(iterator, iterator_init))),
            condition,
            execution: Some(Box::new(execution)),
            stmts,
        })
    }
}

fn iterator_owner(ty: TypeIndex, symbols: &dyn Resolution) -> Option<(TypeIndex, bool)> {
    if ty.is_empty() {
        return None;
    }
    match symbols.get_type(ty).unqualified() {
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
    let requirement = if mode == TempForBinding::MutRef {
        "IteratorMut<T>"
    } else {
        "Iterator<T> or IteratorMut<T>"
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
