use super::{ForStatement, Statement, Variable};
use crate::ast::{
    EnumBool, TypeIndex,
    config::Config,
    expression::{CompAtom, Expression, FuncCall, UnaryExpr, operators::Operator},
    generic::InterfaceRequire,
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
        let iterator = Expression::new(config, iterator, symbols, context);
        if config.is_poisoned() {
            return Self::Poison;
        }
        let ty = iterator.type_inference(config, symbols);
        let Some((owner, borrowed)) = iterator_owner(ty, symbols) else {
            return invalid_iterator(config, mode, "a mutable iterator is required", span);
        };
        let ty = ty.with_immutability(false, symbols);
        let iterator_init = crate::ast::linear::build::checked(&iterator, symbols, Some(ty));
        let iterator = Rc::new(Variable {
            constant: false,
            read_count: Cell::new(3),
            declaration_span: span,
            name: format!("$for.{}.{}", binding.0, binding.1.start),
            var_type: ty,
            invalid: false,
            constant_source: None,
            #[cfg(test)]
            init_val: Some(Box::new(iterator)),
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
            let receiver = if borrowed {
                Expression::VarValueE(iterator.clone(), span)
            } else {
                Expression::UnaryExprE(
                    UnaryExpr::checked_operator(
                        if mutable_self {
                            Operator::MutOf
                        } else {
                            Operator::AddressOf
                        },
                        CompAtom::VarValueA(iterator.clone(), span),
                        iterator.var_type,
                        symbols,
                    ),
                    span,
                )
            };
            let symbol = symbols.get_interface(index, generic);
            if !symbol.has_self || !symbol.params.is_empty() {
                return invalid_iterator(config, mode, &format!("{name}: invalid signature"), span);
            }
            let index = if generic {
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
            calls.push(Expression::FuncCallE(
                FuncCall {
                    pipeline: false,
                    callee: None,
                    func: EnumBool::True(index),
                    args: vec![receiver],
                },
                span,
            ));
        }
        let [value, condition, advance]: [Expression; 3] =
            calls.try_into().expect("three iterator methods");
        let returned = value.type_inference(config, symbols);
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
        let element_init = crate::ast::linear::build::checked(&value, symbols, Some(element_type));
        let element = Rc::new(Variable {
            constant: false,
            read_count: Default::default(),
            declaration_span: binding.1,
            name: binding.0,
            var_type: element_type,
            invalid: false,
            constant_source: None,
            #[cfg(test)]
            init_val: Some(Box::new(value)),
        });
        let mut child = super::control::child_context(context, SupperScopeType::For);
        if !child.declare(config, element.clone(), binding.1) {
            return Self::Poison;
        }
        let mut stmts = vec![Self::declare_operand(element, element_init)];
        stmts.extend(Self::parse_scope(config, scope, symbols, &mut child));
        let execution = match crate::ast::linear::build::checked(&advance, symbols, None) {
            Ok(input) => Statement::Evaluate(input),
            Err(error) => Statement::LoweringError(error),
        };
        let condition = match crate::ast::linear::build::checked(&condition, symbols, None) {
            Ok(input) => input,
            Err(error) => return Self::LoweringError(error),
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
