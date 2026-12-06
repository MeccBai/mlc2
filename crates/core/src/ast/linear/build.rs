use super::{EirError, EirPlanner, ExprResult, OperandInput, OperandSource};
use crate::ast::{
    Config, TypeIndex,
    expression::{ConstValue, Expression, InitialList},
    symbols::{EnumBool, Resolution, StatementContext},
};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::{Spanned, TempExpr, TempLiteralKind};

pub(in crate::ast) fn evaluate(
    config: &mut Config,
    expr: Spanned<TempExpr>,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<OperandInput, EirError> {
    build(config, expr, symbols, context, false)
}

pub(in crate::ast) fn condition(
    config: &mut Config,
    expr: Spanned<TempExpr>,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<OperandInput, EirError> {
    build(config, expr, symbols, context, true)
}

fn build(
    config: &mut Config,
    (expr, span): Spanned<TempExpr>,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
    require_bool: bool,
) -> Result<OperandInput, EirError> {
    let (source, ty) = match expr {
        TempExpr::Literal {
            kind: TempLiteralKind::String,
            text,
        } => {
            let Some(value) = mlc_syntax::string_literal::decode(&text) else {
                config.submit_error(
                    CompileError::IllegalUse(IllegalUseError::InvalidStringLiteral),
                    span,
                );
                return Err(EirError { span });
            };
            let ty = symbols.local_type("str").expect("native str type");
            crate::ast::semantic::value(config, symbols, span, ty, "variable", None);
            (
                OperandSource::String {
                    value,
                    expected: None,
                    span,
                },
                ty,
            )
        }
        TempExpr::Literal { kind, text } => {
            let literal = ConstValue::new((kind, text), symbols);
            crate::ast::semantic::value(config, symbols, span, literal.ty, "number", None);
            let ty = literal.ty;
            (
                OperandSource::Result {
                    value: ExprResult::Const { literal, span },
                    span,
                },
                ty,
            )
        }
        TempExpr::Path(path) if path.segments.len() == 1 => {
            let variable = crate::ast::expression::creator::lookup::variable(
                config, &path, symbols, context, span,
            )
            .map_err(|()| EirError { span })?;
            let global = symbols.local().owns_global(&variable);
            if global && !variable.constant && context.is_some_and(|context| {
                matches!(*context.belong(), EnumBool::False(index) if !index.is_empty() && symbols.get_function_regular(index).constant)
            }) {
                config.submit_error(CompileError::IllegalUse(IllegalUseError::ConstantEvaluation {
                    reason: "const functions cannot access global var or val bindings".into(),
                }), span);
                return Err(EirError { span });
            }
            let declaration = variable.declaration_span;
            let kind = if declaration.end == 0 {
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
            let id = variable.as_ref().into();
            let value = if global {
                ExprResult::Global { id, span }
            } else {
                ExprResult::Variable { id, span }
            };
            (OperandSource::Result { value, span }, variable.var_type)
        }
        TempExpr::Init { target, values } => {
            let initializer =
                Expression::resolve_initializer(config, target, values, span, symbols, context)
                    .ok_or(EirError { span })?;
            return emit_initializer(config, initializer, span, symbols, require_bool);
        }
        TempExpr::Array(values) => {
            let initializer = Expression::resolve_array(config, values, span, symbols, context)
                .ok_or(EirError { span })?;
            return emit_initializer(config, initializer, span, symbols, require_bool);
        }
        TempExpr::Call { callee, args } => {
            let call = Expression::resolve_call(config, callee, args, span, symbols, context);
            let call = Expression::finish(config, call, span, symbols, context);
            return emit_checked(config, call, symbols, require_bool, span);
        }
        expr => {
            let expression = Expression::new(config, (expr, span), symbols, context);
            return emit_checked(config, expression, symbols, require_bool, span);
        }
    };
    finish_operand(config, symbols, span, ty, require_bool, Some(source))
}

fn finish_operand(
    config: &mut Config,
    symbols: &dyn Resolution,
    span: crate::parser::out::Span,
    ty: TypeIndex,
    require_bool: bool,
    source: Option<OperandSource>,
) -> Result<OperandInput, EirError> {
    if require_bool {
        let boolean = symbols.get_base(crate::ast::types::base_type::DataType::Boolean, 1, false);
        if ty.is_empty() || !ty.type_check(false, &boolean, symbols) {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::ExpressionMustConditional),
                span,
            );
            return Err(EirError { span });
        }
    }
    Ok(OperandInput {
        source: source.ok_or(EirError { span })?,
        target: None,
        transfer: None,
    })
}

fn emit_checked(
    config: &mut Config,
    expression: Expression,
    symbols: &mut dyn Resolution,
    require_bool: bool,
    span: crate::parser::out::Span,
) -> Result<OperandInput, EirError> {
    if config.is_poisoned() || expression.is_poisoned() {
        return Err(EirError { span });
    }
    if require_bool && !expression.is_condition(config, symbols) {
        config.submit_error(
            CompileError::IllegalUse(IllegalUseError::ExpressionMustConditional),
            span,
        );
        return Err(EirError { span });
    }
    checked(&expression, symbols, None)
}

fn emit_initializer(
    config: &mut Config,
    initializer: InitialList,
    span: crate::parser::out::Span,
    symbols: &dyn Resolution,
    require_bool: bool,
) -> Result<OperandInput, EirError> {
    if config.is_poisoned() {
        return Err(EirError { span });
    }
    let ty = match &initializer {
        InitialList::Array { ty, .. } => *ty,
        InitialList::List { onwer, .. } => onwer.unwrap_or(TypeIndex::empty()),
        InitialList::String { .. } => unreachable!("string literals are built separately"),
    };
    crate::ast::semantic::value(config, symbols, span, ty, "variable", None);
    let source = EirPlanner::new(symbols).initializer(&initializer, None, span);
    finish_operand(config, symbols, span, ty, require_bool, source)
}

pub(in crate::ast) fn checked(
    expression: &Expression,
    symbols: &dyn Resolution,
    target: Option<TypeIndex>,
) -> Result<OperandInput, EirError> {
    EirPlanner::new(symbols)
        .operand(expression, target)
        .ok_or(EirError {
            span: expression.span(),
        })
}
