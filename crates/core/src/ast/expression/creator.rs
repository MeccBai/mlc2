use crate::ast::symbols::Resolution;
mod builtins;
mod calls;
mod function_args;
mod function_pointer;
mod generic_call;
mod inferred_call;
mod initializers;
pub(in crate::ast) mod lookup;

use std::collections::HashMap;
use std::rc::Rc;

use super::operators::Operator;
use super::{
    Access, CompAtom, Composite, ConstValue, Expression, FuncCall, InitialList, UnaryExpr,
};
use crate::ast::symbol_name::SymbolName;
use crate::ast::types::CompileType;
use crate::ast::types::ListType;
use crate::ast::types::base_type::DataType;
use crate::ast::{
    EnumBool, SymbolTable, TypeIndex, config::Config, expression::Expression::InitListE,
    statement::Variable, types::resolve_type,
};
use crate::diagnostic::error::{CompileError, IllegalUseError, ResolveError};

use crate::parser::out::{
    Spanned, TempCallee, TempExpr,
    TempExpr::{
        Array, Binary, Call, Group, Init, Literal, MacroCall, MacroMember, Member, Path, Unary,
    },
    TempLiteralKind,
    TempLiteralKind::{Boolean, Float, Integer, Null},
};

impl Expression {
    pub fn null() -> Self {
        Expression::ConstValueE(ConstValue::null(), (0..0).into())
    }

    pub fn new(
        config: &mut Config,
        temp_expr: Spanned<TempExpr>,
        symbols: &mut dyn Resolution,
        context: Option<&crate::ast::symbols::StatementContext>,
    ) -> Self {
        let span = temp_expr.1;
        if config.is_poisoned() {
            return Self::Poison(span);
        }
        let expression = Self::create(config, temp_expr, symbols, context);
        Self::finish(config, expression, span, symbols, context)
    }

    pub(in crate::ast) fn finish(
        config: &mut Config,
        expression: Self,
        span: crate::parser::out::Span,
        symbols: &mut dyn Resolution,
        context: Option<&crate::ast::symbols::StatementContext>,
    ) -> Self {
        if !config.is_poisoned() {
            if let Self::FuncCallE(call, span) = &expression {
                if call.callee.is_none()
                    && match call.func {
                        EnumBool::False(index) => symbols
                            .get_function_regular(index)
                            .attributes
                            .iter()
                            .any(|attribute| {
                                matches!(
                                    attribute,
                                    crate::ast::attribute::FuncAttribute::Interrupt(_)
                                )
                            }),
                        EnumBool::True(index) => symbols
                            .get_interface(index, false)
                            .attributes
                            .iter()
                            .any(|attribute| {
                                matches!(
                                    attribute,
                                    crate::ast::attribute::FuncAttribute::Interrupt(_)
                                )
                            }),
                    }
                {
                    config.submit_error(
                        CompileError::IllegalUse(IllegalUseError::InterruptCall),
                        *span,
                    );
                    return Self::Poison(*span);
                }
                crate::ast::function::constant::check_call_boundary(
                    call, symbols, config, context, *span,
                );
            }
            if let Some(context) = context {
                expression.check_constant_context(symbols, config, context);
            }
        }
        if config.is_poisoned() {
            Self::Poison(span)
        } else {
            crate::ast::semantic::expression(config, &expression, symbols);
            expression.with_span(span)
        }
    }

    fn create(
        config: &mut Config,
        temp_expr: Spanned<TempExpr>,
        symbols: &mut dyn Resolution,
        context: Option<&crate::ast::symbols::StatementContext>,
    ) -> Self {
        let (expr, span) = temp_expr;

        match expr {
            Literal { kind, text } => match kind {
                Integer | Float | Boolean | Null => {
                    Self::ConstValueE(ConstValue::new((kind, text), symbols), span)
                }
                TempLiteralKind::String => match mlc_syntax::string_literal::decode(&text) {
                    Some(value) => Self::InitListE(InitialList::from_string(value), span),
                    None => {
                        config.submit_error(
                            CompileError::IllegalUse(IllegalUseError::InvalidStringLiteral),
                            span,
                        );
                        Self::Poison(span)
                    }
                },
            },
            Path(path) => {
                if path.segments.len() > 1 {
                    return match symbols.enum_value(config, &path) {
                        Ok(value) => {
                            let CompileType::Enum(enumeration) =
                                symbols.get_type(value.enum_type).unqualified()
                            else {
                                unreachable!()
                            };
                            let Some(initializer) = enumeration.values.get(value.value).cloned()
                            else {
                                config.submit_error(
                                    CompileError::IllegalUse(
                                        IllegalUseError::InvalidBuiltinArgument {
                                            name: "enum value is not initialized".into(),
                                        },
                                    ),
                                    span,
                                );
                                return Self::Poison(span);
                            };
                            match initializer {
                                Self::ConstValueE(mut constant, _) => {
                                    constant.ty = value.enum_type;
                                    Self::ConstValueE(constant, span)
                                }
                                initializer => Self::InitListE(
                                    InitialList::List {
                                        onwer: Some(value.enum_type),
                                        values: vec![initializer],
                                    },
                                    span,
                                ),
                            }
                        }
                        Err(error) => {
                            config.submit_error(CompileError::Resolve(error), span);
                            Self::Poison(span)
                        }
                    };
                }

                match lookup::variable(config, &path, symbols, context, span) {
                    Ok(variable) => Self::VarValueE(variable, span),
                    Err(()) => Self::Poison(span),
                }
            }
            Unary { op, value } => {
                let expr = Self::new(config, *value, symbols, context);
                if expr.is_poisoned() {
                    return Self::Poison(span);
                }
                // Initializer lists are not expression atoms. Borrow an initialized
                // value instead of trying to take the address of an initializer.
                if matches!(expr, Self::InitListE(_, ..)) {
                    config.submit_error(
                        CompileError::IllegalUse(IllegalUseError::InvalidAssignment),
                        span,
                    );
                    return Self::Poison(span);
                }
                let unary_type = expr.type_inference(config, symbols);
                if !unary_type.is_empty()
                    && matches!(
                        symbols.get_type(unary_type).unqualified(),
                        CompileType::Function(_)
                    )
                    && !matches!(op, Operator::AddressOf | Operator::MutOf)
                {
                    config.submit_error(
                        CompileError::IllegalUse(IllegalUseError::InvalidFunctionPointerOperation),
                        span,
                    );
                    return Self::Poison(span);
                }
                if op == Operator::MutOf
                    && !crate::TypeInfer::new(config, symbols)
                        .assignable_with_type(&expr, unary_type)
                {
                    config.submit_error(
                        CompileError::IllegalUse(IllegalUseError::InvalidAssignment),
                        span,
                    );
                    return Self::null();
                }
                if !unary_type.is_empty()
                    && matches!(symbols.get_type(unary_type).unqualified(), CompileType::Str)
                    && !matches!(op, Operator::AddressOf | Operator::MutOf)
                {
                    config.submit_error(
                        CompileError::IllegalUse(IllegalUseError::InvalidStringOperation),
                        span,
                    );
                    return Self::Poison(span);
                }
                if op == Operator::Dereference {
                    if !unary_type.is_ref(symbols) {
                        config.submit_error(
                            CompileError::IllegalUse(IllegalUseError::InvalidDereference),
                            span,
                        );
                        return Self::Poison(span);
                    }
                }
                let value = CompAtom::from_expr(expr);

                Expression::UnaryExprE(
                    UnaryExpr::checked_operator(op, value, unary_type, symbols),
                    span,
                )
            }
            Binary {
                mut operands,
                operators,
            } => {
                if operators == [Operator::Index] && operands.len() == 2 {
                    let index = Self::new(config, operands.pop().unwrap(), symbols, context);
                    let base = Self::new(config, operands.pop().unwrap(), symbols, context);
                    let base_type = base.type_inference(config, symbols);
                    let index_type = index.type_inference(config, symbols);
                    if config.is_poisoned() {
                        return Self::Poison(span);
                    }
                    let access = match symbols.get_type(base_type).unqualified() {
                        CompileType::List(list) => Some((list.element_type, None)),
                        CompileType::Ref(reference) => {
                            Some((TypeIndex::empty(), Some(reference.mut_base)))
                        }
                        _ => None,
                    };
                    let Some((element, reference)) =
                        access.filter(|_| index_type.is_integer(symbols))
                    else {
                        config.submit_error(
                            CompileError::IllegalUse(IllegalUseError::InvalidIndexAccess),
                            span,
                        );
                        return Self::Poison(span);
                    };
                    let (owner, ty, writable) = if let Some(writable) = reference {
                        let owner = base_type.deref(symbols).expect("checked reference element");
                        let ty = if writable {
                            owner
                        } else {
                            owner.with_immutability(true, symbols)
                        };
                        (owner, ty, writable)
                    } else {
                        let writable = crate::TypeInfer::new(config, symbols)
                            .assignable_with_type(&base, base_type);
                        let ty = if base_type.is_immutable(symbols) {
                            element.with_immutability(true, symbols)
                        } else {
                            element
                        };
                        (base_type, ty, writable)
                    };
                    return Self::UnaryExprE(
                        UnaryExpr::Access(Access::Index {
                            base: Box::new(base),
                            index: Box::new(index),
                            projection: super::Projection {
                                owner,
                                ty,
                                through_ref: reference.is_some(),
                                writable,
                            },
                        }),
                        span,
                    );
                }
                let mut expressions = operands
                    .into_iter()
                    .map(|operand| {
                        let expr = Self::new(config, operand, symbols, context);
                        CompAtom::from_expr(expr)
                    })
                    .collect::<Vec<_>>();

                if config.is_poisoned() {
                    return Self::Poison(span);
                }
                expressions.iter().for_each(|expr| {
                    let ty = expr.type_inference(config, symbols);
                    if !ty.is_empty()
                        && matches!(symbols.get_type(ty).unqualified(), CompileType::Function(_))
                    {
                        config.submit_error(
                            CompileError::IllegalUse(
                                IllegalUseError::InvalidFunctionPointerOperation,
                            ),
                            span,
                        );
                        return;
                    }
                    if !ty.is_empty()
                        && matches!(symbols.get_type(ty).unqualified(), CompileType::Str)
                    {
                        config.submit_error(
                            CompileError::IllegalUse(IllegalUseError::InvalidStringOperation),
                            span,
                        );
                        return;
                    }
                    if !ty.is_empty() && ty.is_ref(symbols) {
                        config.submit_error(
                            CompileError::IllegalUse(IllegalUseError::CannotInferType),
                            span,
                        );
                    }
                });

                // Give integer constants the operand type before lowering comparisons
                // or arithmetic. A comparison's result type is bool, not its input type.
                let order = expressions
                    .iter()
                    .enumerate()
                    .filter_map(|(index, value)| (!value.is_const(symbols)).then_some(index))
                    .chain(0..expressions.len())
                    .collect::<Vec<_>>();
                let target = order.into_iter().find_map(|index| {
                    let ty = expressions[index].type_inference(config, symbols);
                    if ty.is_empty() {
                        return None;
                    }
                    matches!(
                        symbols.get_type(ty).unqualified(),
                        CompileType::Base(base) if base.data_type() == DataType::Integer
                    )
                    .then_some(ty)
                });
                if let Some(target) = target {
                    let target = target.with_immutability(false, symbols);
                    for atom in &mut expressions {
                        let ty = atom.type_inference(config, symbols);
                        if atom.is_const(symbols)
                            && !ty.is_empty()
                            && matches!(symbols.get_type(ty).unqualified(), CompileType::Base(base) if base.data_type()==DataType::Integer)
                        {
                            if ty.with_immutability(false, symbols) == target {
                                continue;
                            }
                            let value = atom.clone().to_expression().const_fold(config, symbols);
                            value.check_constant_range(target, config, symbols, value.span());
                            if config.is_poisoned() {
                                return Self::Poison(span);
                            }
                            *atom =
                                CompAtom::from_expr(value.normalize_initializer(target, symbols));
                        }
                    }
                }
                Expression::CompositeE(
                    Composite {
                        members: expressions,
                        operators,
                    },
                    span,
                )
            }
            TempExpr::MacroLiteral {
                target,
                literal,
                check_only,
            } => {
                let Some(target) = resolve_type(
                    config,
                    *target,
                    symbols,
                    context.map(|cx| cx as &dyn crate::ast::types::TypeContext),
                ) else {
                    return Self::Poison(span);
                };
                let mut probe = config.clone();
                probe.semantic = None;
                let checking = if check_only { &mut probe } else { config };
                let value =
                    Self::new(checking, *literal, symbols, context).const_fold(checking, symbols);
                let literal = matches!(value, Self::ConstValueE(..) | Self::InitListE(..))
                    && value.is_const(symbols);
                let valid = literal
                    && crate::TypeInfer::new(checking, symbols).check(
                        &value,
                        target,
                        crate::infer::CheckMode::Initialization,
                        span,
                    );
                if check_only {
                    return Self::ConstValueE(
                        ConstValue {
                            value: valid.to_string(),
                            ty: symbols.get_base(DataType::Boolean, 1, false),
                        },
                        span,
                    );
                }
                if !valid {
                    checking.submit_error(CompileError::IllegalUse(IllegalUseError::ConstantEvaluation { reason: "std::meta::insert requires a literal compatible with the target type".into() }), span);
                    return Self::Poison(span);
                }
                value.normalize_initializer(target, symbols)
            }
            TempExpr::MacroAutoCall { value, method } => {
                Self::auto_call(config, *value, method, span, symbols, context)
            }
            TempExpr::MacroRequire {
                value,
                requirement,
                allow_reference,
            } => {
                use crate::ast::generic::GenericRequire;
                let value = Self::new(config, *value, symbols, context);
                if value.is_poisoned() {
                    return Self::Poison(span);
                }
                let ty = value.type_inference(config, symbols);
                let Some(index) = GenericRequire::find(config, &requirement, symbols) else {
                    config
                        .submit_error(CompileError::Resolve(ResolveError::UnknownConstraint), span);
                    return Self::Poison(span);
                };
                if ty.is_empty() {
                    return Self::Poison(span);
                }
                let result = index.matches_with_reference(ty, symbols, allow_reference);
                Self::ConstValueE(
                    ConstValue {
                        value: result.to_string(),
                        ty: symbols.get_base(DataType::Boolean, 1, false),
                    },
                    span,
                )
            }
            TempExpr::MacroContain { left, right } => {
                use crate::ast::generic::GenericRequire;
                let (Some(left), Some(right)) = (
                    GenericRequire::find(config, &left, symbols),
                    GenericRequire::find(config, &right, symbols),
                ) else {
                    config.submit_error(
                        CompileError::IllegalUse(IllegalUseError::ConstantEvaluation {
                            reason: "std::meta::contain expects two declared generic constraints"
                                .into(),
                        }),
                        span,
                    );
                    return Self::Poison(span);
                };
                let value = symbols
                    .get_generic(left)
                    .contains(symbols.get_generic(right), symbols);
                Self::ConstValueE(
                    ConstValue {
                        value: value.to_string(),
                        ty: symbols.get_base(DataType::Boolean, 1, false),
                    },
                    span,
                )
            }
            MacroCall { .. } | MacroMember { .. } => {
                config.submit_error(
                    CompileError::IllegalUse(IllegalUseError::MacroExpansionRequired),
                    span,
                );
                Self::Poison(span)
            }
            Group(inner) => Expression::new(config, *inner, symbols, context),
            Call { callee, args } => {
                Self::resolve_call(config, callee, args, span, symbols, context)
            }
            Member {
                base,
                indirect,
                name,
                name_span,
            } => {
                let owner = Expression::new(config, *base, symbols, context);
                if owner.is_poisoned() {
                    return Self::Poison(span);
                }
                let receiver = owner.is_receiver(context);
                let mut owner_type = owner.type_inference(config, symbols);
                let source_type = owner_type;
                if config.is_poisoned() {
                    return Self::Poison(span);
                }
                if !owner_type.is_empty() && indirect {
                    if !owner_type.is_ref(symbols) {
                        config.submit_error(
                            CompileError::IllegalUse(IllegalUseError::MemberAccessViolation),
                            span,
                        );
                        return Self::null();
                    }
                    owner_type = owner_type.deref(symbols).unwrap();
                }
                let member = match symbols.get_type(owner_type).unqualified() {
                    CompileType::Unit(unit) => unit
                        .members
                        .iter()
                        .enumerate()
                        .find(|(_, member)| member.name == name && (receiver || member.public))
                        .map(|(field, member)| (field, member.member_type)),
                    _ => None,
                };
                let Some((field, ty)) = member else {
                    config.submit_error(
                        CompileError::IllegalUse(IllegalUseError::MemberAccessViolation),
                        name_span,
                    );
                    return Self::Poison(span);
                };
                let writable = if indirect {
                    matches!(symbols.get_type(source_type).unqualified(), CompileType::Ref(reference) if reference.mut_base)
                } else {
                    crate::TypeInfer::new(config, symbols).assignable_with_type(&owner, owner_type)
                };
                let ty = if owner_type.is_immutable(symbols) {
                    ty.with_immutability(true, symbols)
                } else {
                    ty
                };
                Self::UnaryExprE(
                    UnaryExpr::Access(Access::Member {
                        base: Box::new(CompAtom::from_expr(owner)),
                        indirect,
                        name,
                        field,
                        projection: super::Projection {
                            owner: owner_type,
                            ty,
                            through_ref: indirect,
                            writable,
                        },
                    }),
                    span,
                )
            }
            Init { target, values } => {
                Self::resolve_initializer(config, target, values, span, symbols, context)
                    .map_or_else(|| Self::Poison(span), |list| InitListE(list, span))
            }
            Array(values) => Self::resolve_array(config, values, span, symbols, context)
                .map_or_else(|| Self::Poison(span), |list| InitListE(list, span)),
        }
    }
}

#[cfg(test)]
mod tests;
