//! Lower checked builtin plans, preserving recipes for later CTFE.
use crate::operand::{OperandModel, ResolvedOperand};
use mlc_builtin::{Builtin, invoke};
use mlc_elir::{ElirError, OperandInput, OperandSource};
use mlc_eval::ConstantValue;
use mlc_syntax::{operators::Operator, parser::out::Span};

pub fn validate_counts(
    definition: &mlc_builtin::BuiltinDefinition,
    types: usize,
    arguments: usize,
) -> Result<(), crate::diagnostic::error::IllegalUseError> {
    use crate::diagnostic::error::IllegalUseError;
    if !invoke::accepts_types(definition, types) {
        return Err(IllegalUseError::GenericCountMismatch);
    }
    if arguments != definition.arguments {
        return Err(IllegalUseError::ArgumentCountMismatch);
    }
    Ok(())
}
type Inputs<M> = Vec<(ResolvedOperand<M>, Span)>;

pub trait Host<M: OperandModel> {
    fn symbols(&self) -> &M::Symbols<'_>;
    fn bit_pattern(&mut self, ty: M::TypeIndex) -> M::TypeIndex;
    fn prepare(
        &mut self,
        config: &mut M::Config,
        value: ResolvedOperand<M>,
        target: M::TypeIndex,
        span: Span,
    ) -> Result<OperandInput<M>, ElirError>;
}

pub fn lower<M: OperandModel>(
    config: &mut M::Config,
    host: &mut dyn Host<M>,
    kind: Builtin,
    mut plan: invoke::Plan<M>,
    mut operands: Inputs<M>,
    span: Span,
    empty: impl FnOnce() -> M::TypeIndex,
) -> Result<ResolvedOperand<M>, ElirError> {
    let result_type = plan.result_type;
    if let Some(fields) = plan.take_fields(operands[0].0.source.as_mut()) {
        return Ok(ResolvedOperand::value(
            plan.source(kind, fields, span),
            result_type.unwrap(),
        ));
    }
    let recipe = match kind {
        Builtin::StrEq | Builtin::StrAt | Builtin::StrView => operands
            .iter()
            .map(|(value, _)| value.constant.clone())
            .collect::<Option<Vec<_>>>()
            .map(|values| ConstantValue::StringOperation {
                kind,
                values,
                ty: result_type.unwrap(),
                span,
            }),
        Builtin::Cast
        | Builtin::StrLen
        | Builtin::StrFirstByte
        | Builtin::ConstCStr
        | Builtin::StrAsPtr => {
            operands[0]
                .0
                .constant
                .clone()
                .map(|value| ConstantValue::BuiltinUnary {
                    kind,
                    value: Box::new(value),
                    ty: result_type.expect("value builtin"),
                })
        }
        _ => None,
    };
    if matches!(kind, Builtin::StrLen | Builtin::StrFirstByte)
        && let Some(recipe) = &recipe
        && recipe.is_inline()
        && let Some(literal) = recipe.clone().scalar(config, host.symbols())
    {
        return Ok(ResolvedOperand::<M>::scalar_constant(literal, span));
    }
    let values = operands
        .into_iter()
        .zip(plan.targets)
        .map(|((value, at), target)| {
            if let Some(target) = target {
                return host.prepare(config, value, target, at);
            }
            if let Some(wide) = invoke::wide_integer(kind, at, || {
                inline_integer::<M>(&value, config, host.symbols())
            }) {
                return Ok(wide);
            }
            value.into_input(at)
        })
        .collect::<Result<Vec<_>, _>>()?;

    let source = plan.source(kind, values, span);
    let mut result = ResolvedOperand::value(source, result_type.unwrap_or_else(empty));
    result.constant = recipe;
    Ok(result)
}

pub fn inline_integer<M: OperandModel>(
    value: &ResolvedOperand<M>,
    config: &mut M::Config,
    symbols: &M::Symbols<'_>,
) -> Option<i128> {
    if M::base(symbols, value.ty)?.data_type() != mlc_core::DataType::Integer {
        return None;
    }
    let literal = value
        .constant
        .as_ref()
        .filter(|v| v.is_inline())?
        .clone()
        .scalar(config, symbols)?;
    M::literal(&literal).parse().ok()
}

pub fn bit_operation<M: OperandModel>(
    config: &mut M::Config,
    op: Operator,
    operands: Inputs<M>,
    span: Span,
    host: &mut dyn Host<M>,
    invalid: impl Fn(&mut M::Config) -> ElirError,
) -> Result<ResolvedOperand<M>, ElirError> {
    if !invoke::bit_arguments(
        operands
            .iter()
            .map(|(value, _)| M::base(host.symbols(), value.ty)),
    ) {
        return Err(invalid(config));
    }
    let mut sources = Vec::with_capacity(operands.len());
    let mut recipes = Vec::with_capacity(operands.len());
    let mut ty = None;
    for (value, at) in operands {
        let pattern = host.bit_pattern(value.ty);
        ty = Some(pattern);
        let ty = pattern;
        let recipe = value
            .constant
            .clone()
            .map(|value| ConstantValue::BitPattern(Box::new(value), ty));
        let mut source = OperandSource::Unary {
            op: Operator::BitPattern,
            input: Box::new(value.into_input(at)?.source),
            ty,
            span: at,
        };
        if let Some(recipe) = &recipe
            && recipe.is_inline()
            && let Some(literal) = recipe.clone().scalar(config, host.symbols())
        {
            source = ResolvedOperand::<M>::scalar_constant(literal, at)
                .into_input(at)?
                .source;
        }
        sources.push(source);
        recipes.push(recipe);
    }
    let ty = ty.ok_or_else(|| invalid(config))?;
    let recipe = if op == Operator::BitNot {
        recipes
            .pop()
            .flatten()
            .map(|value| ConstantValue::BitNot(Box::new(value)))
    } else {
        recipes
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .map(|values| ConstantValue::Infix(values, vec![op.clone()]))
    };
    if let Some(recipe) = &recipe
        && recipe.is_inline()
        && let Some(literal) = recipe.clone().scalar(config, host.symbols())
    {
        return Ok(ResolvedOperand::<M>::scalar_constant(literal, span));
    }
    let source = if op == Operator::BitNot {
        OperandSource::Unary {
            op,
            input: Box::new(sources.pop().expect("unary builtin argument")),
            ty,
            span,
        }
    } else {
        OperandSource::Composite {
            operands: sources,
            operators: vec![op],
            span,
        }
    };
    let mut result = ResolvedOperand::value(source, ty);
    result.constant = recipe;
    Ok(result)
}

pub fn atomic_error(
    def: &mlc_builtin::BuiltinDefinition,
    error: invoke::atomic::Error,
) -> crate::diagnostic::error::IllegalUseError {
    use crate::diagnostic::error::IllegalUseError;
    use invoke::atomic::Error;
    match error {
        Error::InvalidReceiver => IllegalUseError::InvalidBuiltinArgument {
            name: def.name.into(),
        },
        Error::InvalidStorage => IllegalUseError::InvalidAtomic,
        Error::InvalidOrder => IllegalUseError::InvalidAtomicOrder,
        Error::InvalidFailure => IllegalUseError::InvalidFailureOrder,
    }
}
