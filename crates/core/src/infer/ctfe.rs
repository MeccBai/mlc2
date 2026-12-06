use crate::ast::{
    Config,
    expression::{Expression, FuncCall, InitialList},
    linear::ConstantData,
    symbols::{EnumBool, Resolution},
};
use crate::constant_eval::{self, CtfeCall};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::Span;

pub(super) fn try_ctfe_call(
    call: &FuncCall,
    config: &mut Config,
    symbols: &dyn Resolution,
    span: Span,
) -> Result<Option<ConstantData>, Span> {
    if config.ctfe_worker {
        return Ok(None);
    }
    let EnumBool::False(index) = call.func else {
        return Ok(None);
    };
    let function = symbols.get_function_regular(index);
    if call.callee.is_some() || !function.constant || !call.args.iter().all(|a| a.is_const(symbols))
    {
        return Ok(None);
    }
    if let Err((reason, span)) = crate::ast::function::constant::validate_call(call, symbols, span)
    {
        config.submit_error(
            CompileError::IllegalUse(IllegalUseError::ConstantEvaluation { reason }),
            span,
        );
        return Err(span);
    }
    if call.args.iter().any(|a| a.contains_todo(symbols)) {
        return Ok(None);
    }
    let Some(result_type) = function.ret_type else {
        return Ok(None);
    };
    let Some(executor) = constant_eval::executor() else {
        return Ok(None);
    };
    let mut arguments = Vec::with_capacity(call.args.len());
    for arg in &call.args {
        let Some(value) = literal_data(arg) else {
            let span = arg.span();
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::ConstantEvaluation {
                    reason: "const function arguments must evaluate to constant values".into(),
                }),
                span,
            );
            return Err(span);
        };
        arguments.push(value);
    }
    let request = CtfeCall {
        function: index,
        name: &function.name,
        result_type,
        arguments: &arguments,
        span,
    };
    match executor.ctfe_call(request, symbols, config) {
        Ok(value) => Ok(value),
        Err(reason) => {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::ConstantEvaluation { reason }),
                span,
            );
            Err(span)
        }
    }
}

pub(super) fn into_semantic_constant(value: ConstantData, span: Span) -> Expression {
    let initializer = match value {
        ConstantData::Scalar(literal) => return Expression::ConstValueE(literal, span),
        ConstantData::String(value) => InitialList::String { value },
        ConstantData::Array { ty, values } => InitialList::Array {
            ty,
            values: values
                .into_iter()
                .map(|value| into_semantic_constant(value, span))
                .collect(),
        },
        ConstantData::Unit { ty, values } => InitialList::List {
            onwer: Some(ty),
            values: values
                .into_iter()
                .map(|value| into_semantic_constant(value, span))
                .collect(),
        },
    };
    Expression::InitListE(initializer, span)
}

fn literal_data(expr: &Expression) -> Option<ConstantData> {
    Some(match expr {
        Expression::ConstValueE(literal, ..) => ConstantData::Scalar(literal.clone()),
        Expression::InitListE(InitialList::String { value }, ..) => {
            ConstantData::String(value.clone())
        }
        Expression::InitListE(InitialList::Array { ty, values }, ..) => ConstantData::Array {
            ty: *ty,
            values: values.iter().map(literal_data).collect::<Option<_>>()?,
        },
        Expression::InitListE(
            InitialList::List {
                onwer: Some(ty),
                values,
            },
            ..,
        ) => ConstantData::Unit {
            ty: *ty,
            values: values.iter().map(literal_data).collect::<Option<_>>()?,
        },
        _ => return None,
    })
}
