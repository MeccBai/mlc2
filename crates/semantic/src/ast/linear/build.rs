use super::check::{MemberAccessError, index_projection, member_projection, validate_unary};
use super::{ConstantData, EirError, ExprResult, OperandInput, OperandSource};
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
pub(in crate::ast) use aggregate::{declared_array, prepare, prepare_binding};
mod binary;
mod builtin;
pub(in crate::ast) mod call;
pub(in crate::ast) mod control;
mod dispatch;
pub(in crate::ast) mod environment;
mod interface;
mod overload;
mod route;
use crate::parser::out::{Span, Spanned, TempExpr, TempLiteralKind, TempType};
pub(in crate::ast) use interface::infer_instance as infer_interface;
pub(crate) use overload::call_target;

pub(in crate::ast) fn evaluate(
    config: &mut Config,
    expr: Spanned<TempExpr>,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<OperandInput, EirError> {
    build(config, expr, symbols, context, false).map(|(input, _)| input)
}

pub(in crate::ast) fn condition(
    config: &mut Config,
    expr: Spanned<TempExpr>,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<(OperandInput, crate::ast::statement::BranchRecipe), EirError> {
    build(config, expr, symbols, context, true)
}

use super::CompilerModel;
use mlc_expression::operand::{OperandModel, Usage};
pub(in crate::ast) type ResolvedOperand = mlc_expression::operand::ResolvedOperand<CompilerModel>;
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

fn build(
    config: &mut Config,
    expr: Spanned<TempExpr>,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
    require_bool: bool,
) -> Result<(OperandInput, crate::ast::statement::BranchRecipe), EirError> {
    let span = expr.1;
    let operand = resolve(config, expr, symbols, context)?;
    condition_input(config, operand, span, symbols, require_bool)
}

pub(in crate::ast) fn condition_input(
    config: &mut Config,
    mut operand: ResolvedOperand,
    span: Span,
    symbols: &dyn SymbolLookup,
    require_bool: bool,
) -> Result<(OperandInput, crate::ast::statement::BranchRecipe), EirError> {
    if require_bool && !matches!(operand.source, Some(OperandSource::Todo { .. })) {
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

use crate::parser::out::{TempCallee, TempPath, TempStmt};
use mlc_expression::Access;

pub(in crate::ast) fn binding_input(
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

pub(in crate::ast) fn resolve(
    config: &mut Config,
    expr: Spanned<TempExpr>,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<ResolvedOperand, EirError> {
    resolve_access(config, expr, Access::Read, symbols, context)
}

fn resolve_access(
    config: &mut Config,
    expr: Spanned<TempExpr>,
    access: Access<'_>,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<ResolvedOperand, EirError> {
    mlc_expression::resolve(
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
) -> Result<ResolvedOperand, EirError> {
    let receiver = is_receiver(&base, context);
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

pub(in crate::ast) fn resolve_as(
    config: &mut Config,
    expr: Spanned<TempExpr>,
    target: TypeIndex,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<ResolvedOperand, EirError> {
    mlc_expression::resolve(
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

pub(in crate::ast) fn compound_value(
    config: &mut Config,
    place: &OperandInput,
    target: TypeIndex,
    op: Operator,
    value: Spanned<TempExpr>,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
    span: Span,
) -> Result<OperandInput, EirError> {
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

pub(in crate::ast) fn place(
    config: &mut Config,
    target: Spanned<TempExpr>,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
    assignment_span: Span,
) -> Result<(OperandInput, TypeIndex), EirError> {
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

fn illegal(config: &mut Config, error: IllegalUseError, span: Span) -> EirError {
    config.submit_error(CompileError::IllegalUse(error), span);
    EirError { span }
}

pub(crate) fn const_arguments(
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
