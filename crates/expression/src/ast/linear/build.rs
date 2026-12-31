use super::check::{MemberAccessError, index_projection, member_projection, validate_unary};
use super::{ConstantData, ElirError, ExprResult, OperandInput, OperandSource};
use crate::ast::ops::*;
use crate::ast::symbols::StatementView;
use crate::ast::symbols::SymbolLookup;
use crate::ast::{
    Config, TypeIndex,
    operand::ConstValue,
    symbols::{EnumBool, Resolution, StatementContext},
};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::{
    constant_eval::ConstantValue,
    infer::{ValueCategory, operator_type},
};
use mlc_syntax::operators::Operator;

mod aggregate;
mod atomic;
mod expand;
pub use aggregate::{
    accepts_string_literal, candidate_for as union_candidate, declared_array, prepare,
    prepare_binding,
};
mod binary;
mod builtin;
pub use builtin::{BuiltinPlanner, address_type};
pub mod call;
pub mod control;
mod dispatch;
pub mod environment;
mod inline_macro;
mod interface;
mod overload;
mod route;
use crate::parser::out::{Span, Spanned, TempExpr, TempLiteralKind, TempType};
pub use interface::infer_instance as infer_interface;
pub use overload::call_target;

pub fn evaluate<'i>(
    config: &mut Config,
    expr: impl crate::IntoInput<'i>,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<OperandInput, ElirError> {
    let expr = expr.into_input();
    let span = expr.1;
    // Macro calls become control scopes and const calls may fold to literals.
    let call = expr.0.is_call();
    let operand = resolve(config, expr, symbols, context)?;
    if !operand.ty.is_empty()
        && (call
            || matches!(
                operand.source,
                Some(
                    OperandSource::Call { .. }
                        | OperandSource::IndirectCall { .. }
                        | OperandSource::BoundCall { .. }
                )
            ))
    {
        config.submit_warning(
            crate::diagnostic::warning::Warning::IgnoredReturnValue {
                ty: operand.ty.format(symbols),
            },
            span,
        );
    }
    operand.into_input(span)
}

pub fn condition<'i>(
    config: &mut Config,
    expr: impl crate::IntoInput<'i>,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<(OperandInput, crate::ast::statement::BranchRecipe), ElirError> {
    let expr = expr.into_input();
    let span = expr.1;
    let operand = resolve(config, expr, symbols, context)?;
    condition_input(config, operand, span, symbols)
}

use super::CompilerModel;
use crate::operand::{OperandModel, Usage};
pub type ResolvedOperand = crate::operand::ResolvedOperand<CompilerModel>;
impl OperandModel for CompilerModel {
    type Context = dyn StatementView;
    fn usage(ctx: &dyn StatementView, id: &super::VariableId, usage: Usage) {
        if let Some(binding) = ctx.lookup(&id.name)
            && binding.declaration_span == id.declaration
        {
            match usage {
                Usage::Read => binding.usage.shared_read(),
                Usage::WriteThrough => binding.usage.require_mut_ref(),
                Usage::WriteBinding => binding.usage.require_mutable(),
            }
        }
    }
    fn shared_reference(ty: TypeIndex, symbols: &Self::Symbols<'_>) -> bool {
        matches!(symbols.get_type(ty).unqualified(symbols),crate::ast::types::CompileType::Ref(r) if !r.mut_base && !r.ownership)
    }
    fn immutable_str(ty: TypeIndex, symbols: &Self::Symbols<'_>) -> bool {
        ty.is_immutable(symbols)
            && matches!(
                symbols.get_type(ty).unqualified(symbols),
                crate::ast::types::CompileType::Str
            )
    }
}

pub fn condition_input(
    config: &mut Config,
    mut operand: ResolvedOperand,
    span: Span,
    symbols: &dyn SymbolLookup,
) -> Result<(OperandInput, crate::ast::statement::BranchRecipe), ElirError> {
    if !matches!(operand.source, Some(OperandSource::Todo { .. })) {
        let boolean = symbols.get_base(crate::ast::types::base_type::DataType::Boolean, 1, false);
        if operand.ty.is_empty() || !operand.ty.type_check(false, &boolean, symbols) {
            return Err(illegal(
                config,
                IllegalUseError::ExpressionMustConditional,
                span,
            ));
        }
    }
    let recipe = crate::ast::statement::BranchRecipe(operand.constant.take());
    Ok((operand.into_input(span)?, recipe))
}

use crate::Access;
use crate::parser::out::TempPath;

pub fn binding_input(
    config: &mut Config,
    symbols: &dyn SymbolLookup,
    context: Option<&dyn StatementView>,
    variable: &crate::ast::statement::Binding,
    global: bool,
    span: Span,
) -> ResolvedOperand {
    let declaration = variable.declaration_span;
    let kind = if context.is_some_and(|context| context.is_parameter(&variable.name)) {
        "parameter"
    } else {
        "variable"
    };
    crate::ast::semantic::value(
        config,
        symbols,
        span,
        variable.var_type,
        kind,
        Some(declaration),
    );
    let id = variable.into();
    let value = if global {
        ExprResult::Global { id, span }
    } else {
        ExprResult::Variable { id, span }
    };
    ResolvedOperand {
        source: Some(OperandSource::Result { value, span }),
        ty: variable.var_type,
        writable: !variable.var_type.is_immutable(symbols),
        initializer: false,
        constant: variable
            .constant_value()
            .cloned()
            .map(ConstantValue::Immediate)
            .or_else(|| {
                (variable.is_constant()
                    && ((config.ctfe_worker() && !global) || config.semantic_index().is_some()))
                .then_some(ConstantValue::Deferred)
            }),
    }
}

pub fn resolve<'i>(
    config: &mut Config,
    expr: impl crate::IntoInput<'i>,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<ResolvedOperand, ElirError> {
    let expr = expr.into_input();
    resolve_access(config, expr, Access::Read, symbols, context)
}

fn resolve_access<'i>(
    config: &mut Config,
    expr: impl crate::IntoInput<'i>,
    access: Access<'_>,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<ResolvedOperand, ElirError> {
    let expr = expr.into_input();
    crate::resolve(
        &mut ExpressionHost {
            config,
            symbols,
            context,
        },
        expr,
        access,
        None,
    )
}
struct ExpressionHost<'a> {
    config: &'a mut Config,
    symbols: &'a mut dyn Resolution,
    context: Option<&'a dyn StatementView>,
}
mod host;

fn is_receiver(value: &ResolvedOperand, context: Option<&dyn StatementView>) -> bool {
    matches!(&value.source, Some(OperandSource::Result { value: ExprResult::Variable { id, .. }, .. }) if id.name == "self" && context.is_some_and(|context| context.lookup("self").is_some()))
}

fn record_receiver(
    config: &Config,
    base: &ResolvedOperand,
    span: Span,
    indirect: bool,
    on_self: bool,
    symbols: &mut dyn Resolution,
) {
    let Some(index) = config.semantic_index() else {
        return;
    };
    if base.ty.is_empty() {
        return;
    }
    if indirect {
        let crate::ast::types::CompileType::Ref(reference) =
            symbols.get_type(base.ty).unqualified(symbols)
        else {
            return;
        };
        let writable = reference.mut_base;
        if let Some(owner) = base.ty.deref(symbols) {
            index.receiver(owner, symbols, span, on_self, writable);
        }
    } else {
        index.receiver(base.ty, symbols, span, on_self, base.writable);
    }
}

fn project_member(
    config: &mut Config,
    base: ResolvedOperand,
    base_span: Span,
    name: &str,
    name_span: Span,
    indirect: bool,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<ResolvedOperand, ElirError> {
    let receiver = is_receiver(&base, context);
    record_receiver(config, &base, base_span, indirect, receiver, symbols);
    let (field, projection) =
        member_projection(base.ty, base.writable, name, indirect, receiver, symbols).map_err(
            |error| {
                illegal(
                    config,
                    IllegalUseError::MemberAccessViolation,
                    match error {
                        MemberAccessError::MissingReference => span,
                        MemberAccessError::MissingMember => name_span,
                    },
                )
            },
        )?;
    let result = base.member(base_span, field, span, projection, context)?;
    crate::ast::semantic::property(config, symbols, span, name, projection);
    Ok(result)
}

fn boolean_constant(value: bool, span: Span, symbols: &mut dyn Resolution) -> ResolvedOperand {
    let ty = symbols.get_base(crate::ast::types::base_type::DataType::Boolean, 1, false);
    scalar_constant(
        ConstValue {
            ty,
            value: value.to_string(),
        },
        span,
    )
}

fn scalar_constant(literal: ConstValue, span: Span) -> ResolvedOperand {
    ResolvedOperand::scalar_constant(literal, span)
}

pub fn resolve_as<'i>(
    config: &mut Config,
    expr: impl crate::IntoInput<'i>,
    target: TypeIndex,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<ResolvedOperand, ElirError> {
    let expr = expr.into_input();
    crate::resolve(
        &mut ExpressionHost {
            config,
            symbols,
            context,
        },
        expr,
        Access::Read,
        Some(target),
    )
}

pub fn compound_value<'i>(
    config: &mut Config,
    place: &OperandInput,
    target: TypeIndex,
    op: Operator,
    value: impl crate::IntoInput<'i>,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
    span: Span,
) -> Result<OperandInput, ElirError> {
    let value = value.into_input();
    use crate::ast::types::{CompileType, base_type::DataType};
    if overload::unit(target, symbols) {
        let at = value.1;
        let right = resolve(config, value, symbols, context)?;
        let left = ResolvedOperand::value(
            OperandSource::Prepared(Box::new(place.clone()), span),
            target,
        );
        let result = overload::resolve(
            config,
            (left, span),
            &op,
            (right, at),
            span,
            symbols,
            context,
        )?;
        return prepare(config, result, target, span, symbols).map(|(input, _)| input);
    }
    if !matches!(symbols.get_type(target).unqualified(symbols), CompileType::Base(base)
        if matches!(base.data_type(), DataType::Integer | DataType::Float))
    {
        return Err(illegal(config, IllegalUseError::InvalidAssignment, span));
    }
    let at = value.1;
    let right = binary::compound_rhs(config, value, target, symbols, context)?;
    crate::constant_eval::reject_zero_divisor(config, &op, right.constant.as_ref(), at, symbols)?;
    let right = right.into_input(at)?;
    Ok(OperandInput {
        source: OperandSource::Composite {
            operands: vec![place.source.clone(), right.source],
            operators: vec![op],
            span,
        },
        target: Some(target),
        transfer: None,
    })
}

pub fn place<'i>(
    config: &mut Config,
    target: impl crate::IntoInput<'i>,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
    assignment_span: Span,
) -> Result<(OperandInput, TypeIndex), ElirError> {
    let target = target.into_input();
    let span = target.1;
    let operand = resolve_access(config, target, Access::Write, symbols, context)?;
    if operand.ty.is_empty() || !operand.is_writable(symbols) {
        return Err(illegal(
            config,
            IllegalUseError::InvalidAssignment,
            assignment_span,
        ));
    }
    operand.require_mutable_binding(context);
    let ty = operand.ty;
    Ok((operand.into_input(span)?, ty))
}

fn illegal(config: &mut Config, error: IllegalUseError, span: Span) -> ElirError {
    config.submit_error(CompileError::IllegalUse(error), span);
    ElirError { span }
}

pub fn const_arguments(
    config: &mut Config,
    declared: &[super::super::const_generic::ConstParam],
    expected: Vec<TypeIndex>,
    args: Vec<Spanned<TempType>>,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Option<super::super::const_generic::ConstArguments> {
    declared
        .iter()
        .zip(expected)
        .zip(args)
        .map(|((param, ty), (argument, span))| {
            let expr = match argument {
                TempType::ConstArgument(expr) => *expr,
                TempType::Path(path) => TempExpr::Path(path),
                _ => {
                    super::super::const_generic::invalid(
                        config,
                        "Expected a constant argument",
                        span,
                    );
                    return None;
                }
            };
            let operand = resolve_as(config, (expr, span), ty, symbols, context).ok()?;
            let (_, recipe) = prepare(config, operand, ty, span, symbols).ok()?;
            let value = recipe.and_then(|recipe| recipe.materialize(config, symbols));
            match value {
                Some(value) => Some((param.name.clone(), (ty, value))),
                None => {
                    super::super::const_generic::invalid(
                        config,
                        "Generic constant argument must be known at compile time",
                        span,
                    );
                    None
                }
            }
        })
        .collect()
}
