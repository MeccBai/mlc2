use super::*;
use crate::ast::symbols::SymbolLookup;

pub(in crate::ast) fn validate(
    config: &mut Config,
    params: &[(TypeIndex, String)],
    count: usize,
    symbols: &dyn SymbolLookup,
    span: Span,
) {
    if params
        .iter()
        .rev()
        .take(count)
        .any(|(ty, _)| ty.has_res(symbols))
    {
        illegal(config, IllegalUseError::EnvironmentOwnsResource, span);
    }
}

pub(super) fn complete(
    config: &mut Config,
    arguments: &mut Vec<(Span, ResolvedOperand)>,
    params: &[(TypeIndex, String)],
    count: usize,
    receiver: bool,
    span: Span,
    symbols: &dyn SymbolLookup,
    context: Option<&dyn crate::ast::symbols::EnvironmentLookup>,
) -> Result<(), EirError> {
    let receiver = usize::from(receiver);
    if count == 0 || arguments.len() == params.len() + receiver {
        return Ok(());
    }
    let fixed = params.len() - count;
    if arguments.len() != fixed + receiver {
        return Err(illegal(config, IllegalUseError::EnvironmentArguments, span));
    }
    for (expected, name) in &params[fixed..] {
        let binding = context
            .and_then(|context| context.environment(name))
            .ok_or_else(|| {
                illegal(
                    config,
                    IllegalUseError::MissingEnvironment { name: name.clone() },
                    span,
                )
            })?;
        let ty = binding.var_type;
        if ty.has_res(symbols) {
            return Err(illegal(
                config,
                IllegalUseError::EnvironmentOwnsResource,
                span,
            ));
        }
        if !expected.is_empty()
            && !expected.is_generic(symbols)
            && !expected.type_check(false, &ty, symbols)
        {
            return Err(illegal(
                config,
                IllegalUseError::EnvironmentTypeMismatch {
                    name: name.clone(),
                    expected: expected.format(symbols),
                    found: ty.format(symbols),
                },
                span,
            ));
        }
        binding.usage.increment();
        arguments.push((
            span,
            ResolvedOperand::value(
                OperandSource::Result {
                    value: ExprResult::Variable {
                        id: binding.as_ref().into(),
                        span,
                    },
                    span,
                },
                ty,
            ),
        ));
    }
    Ok(())
}
