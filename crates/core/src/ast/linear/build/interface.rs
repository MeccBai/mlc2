use super::*;
use crate::ast::symbols::expression_lookup::{
    associated_candidate, bound_method_accessible, interface_accessible, interface_accessible_from,
};
use crate::ast::{
    arena::InterfaceIndex,
    attribute::FuncAttribute,
    linear::Callee,
    types::{TypeContext, resolve_type},
};
use crate::diagnostic::error::ResolveError;
use crate::parser::out::TempType;
use std::collections::HashMap;

pub(super) fn associated(
    config: &mut Config,
    owner: Spanned<TempType>,
    name: &str,
    args: Vec<Spanned<TempExpr>>,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    let owner = resolve_type(
        config,
        owner,
        symbols,
        context.map(|cx| cx as &dyn TypeContext),
    )
    .ok_or(EirError { span })?;
    let owner = owner.with_immutability(false, symbols);
    let mut args = resolve_arguments(config, args, symbols, context)?;
    let Some((index, generic)) = associated_candidate(owner, name, symbols) else {
        config.submit_error(CompileError::Resolve(ResolveError::UnknownInterface), span);
        return Err(EirError { span });
    };
    let symbol = symbols.get_interface(index, generic);
    if symbol.has_self || !interface_accessible(config, symbols, index, generic, false) {
        return Err(illegal(
            config,
            IllegalUseError::MemberAccessViolation,
            span,
        ));
    }
    super::environment::complete(
        config,
        &mut args,
        &symbol.params,
        symbol.environment,
        false,
        span,
        symbols,
        context,
    )?;
    let index = if generic {
        let symbol = symbol.clone();
        let mut bindings = HashMap::new();
        infer_binding(
            config,
            symbol.owner,
            owner,
            &mut bindings,
            &symbol.generic_map,
            span,
            symbols,
        )?;
        for ((expected, _), (_, arg)) in symbol.params.iter().zip(&args) {
            // Owner arguments are fixed. Normal argument checking handles numeric conversions.
            if bindings.len() == symbol.generic_map.len() {
                break;
            }
            infer_binding(
                config,
                *expected,
                arg.ty,
                &mut bindings,
                &symbol.generic_map,
                span,
                symbols,
            )?;
        }
        instantiate(config, index, &bindings, span, symbols, context)?
    } else {
        index
    };
    finish(config, index, args, false, span, symbols)
}

pub(super) fn member(
    config: &mut Config,
    base: Spanned<TempExpr>,
    name: &str,
    name_span: Span,
    indirect: bool,
    args: Vec<Spanned<TempExpr>>,
    callee_span: Span,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    let base_span = base.1;
    let mut base = resolve(config, base, symbols, context)?;
    if indirect && (base.ty.is_empty() || !base.ty.is_ref(symbols)) {
        return Err(illegal(
            config,
            IllegalUseError::MemberAccessViolation,
            callee_span,
        ));
    }
    let owner = if indirect {
        base.ty
            .deref(symbols)
            .ok_or_else(|| illegal(config, IllegalUseError::MemberAccessViolation, callee_span))?
    } else {
        base.ty
    };
    if owner.is_empty() {
        config.submit_error(CompileError::Resolve(ResolveError::UnknownInterface), span);
        return Err(EirError { span });
    }
    use crate::ast::types::{CompileType, base_type::DataType};
    if name == "value"
        && !indirect
        && let CompileType::Enum(enumeration) = symbols.get_type(owner).unqualified()
    {
        if !args.is_empty() {
            return Err(illegal(
                config,
                IllegalUseError::ArgumentCountMismatch,
                span,
            ));
        }
        let ty = enumeration.underlying;
        let constant = base.constant.take();
        if let Some(mut literal) = constant
            .clone()
            .and_then(|value| value.scalar(config, symbols))
        {
            literal.ty = ty;
            return Ok(scalar_constant(literal, span));
        }
        let input = Box::new(base.into_input(base_span)?.source);
        let mut value = ResolvedOperand::value(
            OperandSource::Unary {
                op: Operator::EnumValue,
                input,
                ty,
                span,
            },
            ty,
        );
        value.constant = constant;
        return Ok(value);
    }
    if name == "first_byte" && matches!(symbols.get_type(owner).unqualified(), CompileType::Str) {
        if !args.is_empty() {
            return Err(illegal(
                config,
                IllegalUseError::ArgumentCountMismatch,
                span,
            ));
        }
        let ty = symbols.get_base(DataType::Integer, 8, false);
        if !indirect && let Some(ConstantData::String(value)) = base.take_constant(config, symbols)
        {
            return Ok(scalar_constant(
                ConstValue {
                    ty,
                    value: value.as_bytes().first().copied().unwrap_or(0).to_string(),
                },
                span,
            ));
        }
        let mut input = base.into_input(base_span)?;
        if indirect {
            input.source = OperandSource::Deref {
                source: Box::new(input.source),
                pointee: owner,
                writable: false,
                span: base_span,
            };
        }
        return Ok(ResolvedOperand::value(
            OperandSource::Intrinsic {
                result_type: Some(ty),
                op: crate::ast::linear::Intrinsic::StrFirstByte,
                values: vec![input],
                span,
            },
            ty,
        ));
    }
    if matches!(symbols.get_type(owner).unqualified(), crate::ast::types::CompileType::Unit(unit) if unit.get_member(name).is_some())
    {
        let pointer = project_member(
            config,
            base,
            base_span,
            name,
            name_span,
            indirect,
            callee_span,
            symbols,
            context,
        )?;
        let error = if !pointer.ty.is_empty()
            && matches!(
                symbols.get_type(pointer.ty).unqualified(),
                crate::ast::types::CompileType::Function(_)
            ) {
            IllegalUseError::ExplicitFunctionCallRequired
        } else {
            IllegalUseError::SymbolNotCallable
        };
        return Err(illegal(config, error, callee_span));
    }
    let owner = owner.with_immutability(false, symbols);
    let Some((index, generic)) = associated_candidate(owner, name, symbols) else {
        config.submit_error(CompileError::Resolve(ResolveError::UnknownInterface), span);
        return Err(EirError { span });
    };
    if !interface_accessible(config, symbols, index, generic, is_receiver(&base, context))
        && !bound_method_accessible(context, symbols, owner, name, index, generic)
    {
        return Err(illegal(
            config,
            IllegalUseError::MemberAccessViolation,
            span,
        ));
    }
    method(
        config,
        base,
        base_span,
        index,
        generic,
        indirect,
        args,
        callee_span.start > span.start,
        span,
        symbols,
        context,
    )
}

pub(super) fn auto_call(
    config: &mut Config,
    value: Spanned<TempExpr>,
    name: &str,
    argument_owner: Option<crate::ast::config::FileId>,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    let value_span = value.1;
    let mut base = resolve(config, value, symbols, context)?;
    if base.ty.is_empty() {
        return Err(illegal(
            config,
            IllegalUseError::CannotInferType,
            value_span,
        ));
    }
    let original = base.ty.with_immutability(false, symbols);
    let call_site = argument_owner.unwrap_or(config.file_id());
    let previous = (call_site != config.file_id()).then(|| {
        symbols
            .select_file(call_site)
            .expect("macro argument has a registered call-site scope")
    });
    let mut candidate = associated_candidate(original, name, symbols);
    let mut pointee = None;
    if candidate.is_none() && original.is_ref(symbols) {
        let ty = original.deref(symbols).expect("reference base");
        candidate = associated_candidate(ty.with_immutability(false, symbols), name, symbols);
        pointee = Some(ty);
    }
    let accessible = candidate.is_some_and(|(index, generic)| {
        symbols.get_interface(index, generic).has_self
            && (interface_accessible_from(call_site, symbols, index, generic, false)
                || argument_owner.is_none()
                    && bound_method_accessible(context, symbols, original, name, index, generic))
    });
    if let Some(previous) = previous {
        symbols.restore_scope(previous);
    }
    let Some((index, generic)) = candidate else {
        config.submit_error(CompileError::Resolve(ResolveError::UnknownInterface), span);
        return Err(EirError { span });
    };
    if !accessible {
        return Err(illegal(
            config,
            IllegalUseError::MemberAccessViolation,
            span,
        ));
    }
    let mut indirect = false;
    if let Some(pointee) = pointee {
        if original.is_resource(symbols) {
            let writable = !pointee.is_immutable(symbols);
            let source = Box::new(base.into_input(value_span)?.source);
            base = ResolvedOperand::value(
                OperandSource::Deref {
                    source,
                    pointee,
                    writable,
                    span: value_span,
                },
                pointee,
            );
            base.writable = writable;
        } else {
            indirect = true;
        }
    }
    method(
        config,
        base,
        value_span,
        index,
        generic,
        indirect,
        Vec::new(),
        false,
        span,
        symbols,
        context,
    )
}

fn method(
    config: &mut Config,
    base: ResolvedOperand,
    base_span: Span,
    index: InterfaceIndex,
    generic: bool,
    indirect: bool,
    args: Vec<Spanned<TempExpr>>,
    pipeline: bool,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    let args = resolve_arguments(config, args, symbols, context)?;
    method_values(
        config, base, base_span, index, generic, indirect, args, pipeline, span, symbols, context,
    )
}

pub(super) fn method_values(
    config: &mut Config,
    base: ResolvedOperand,
    base_span: Span,
    index: InterfaceIndex,
    generic: bool,
    indirect: bool,
    mut args: Vec<(Span, ResolvedOperand)>,
    pipeline: bool,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    let symbol = symbols.get_interface(index, generic).clone();
    let mut values = Vec::new();
    if symbol.receiver_type.is_some() {
        let receiver = if indirect {
            base
        } else {
            if symbol.mutable && !base.is_writable(symbols) {
                return Err(illegal(config, IllegalUseError::InvalidAssignment, span));
            }
            let op = if symbol.mutable {
                Operator::MutOf
            } else {
                Operator::AddressOf
            };
            let ty = operator_type(&op, base.ty, symbols).ty;
            let input = Box::new(base.into_input(base_span)?.source);
            ResolvedOperand::value(
                OperandSource::Unary {
                    op,
                    input,
                    ty,
                    span: base_span,
                },
                ty,
            )
        };
        values.push((base_span, receiver));
    }
    super::environment::complete(
        config,
        &mut args,
        &symbol.params,
        symbol.environment,
        false,
        span,
        symbols,
        context,
    )?;
    values.extend(args);
    if let Some(op) = super::atomic::method(&symbol.name) {
        return super::atomic::lower(
            config,
            op,
            values.into_iter().map(|(at, v)| (v, at)).collect(),
            span,
            symbols,
        );
    }
    let index = if generic {
        infer_instance(
            config,
            index,
            values.iter().map(|(_, value)| value.ty),
            span,
            symbols,
            context,
        )?
    } else {
        index
    };
    finish(config, index, values, pipeline, span, symbols)
}

pub(super) fn path_call(
    config: &mut Config,
    index: InterfaceIndex,
    generic: bool,
    explicit: Option<Vec<Spanned<TempType>>>,
    args: Vec<Spanned<TempExpr>>,
    pipeline: bool,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    if !interface_accessible(config, symbols, index, generic, false) {
        return Err(illegal(
            config,
            IllegalUseError::MemberAccessViolation,
            span,
        ));
    }
    if let Some(explicit) = explicit {
        let symbol = symbols.get_interface(index, true).clone();
        if explicit.len() != symbol.generics.len() {
            return Err(illegal(config, IllegalUseError::GenericCountMismatch, span));
        }
        let mut bindings = HashMap::new();
        for (name, arg) in symbol.generics.iter().zip(explicit) {
            let at = arg.1;
            let ty = resolve_type(
                config,
                arg,
                symbols,
                context.map(|cx| cx as &dyn TypeContext),
            )
            .ok_or(EirError { span: at })?;
            bindings.insert(symbol.generic_map[name], ty);
        }
        let index = instantiate(config, index, &bindings, span, symbols, context)?;
        let mut values = resolve_arguments(config, args, symbols, context)?;
        let symbol = symbols.get_interface_regular(index);
        super::environment::complete(
            config,
            &mut values,
            &symbol.params,
            symbol.environment,
            symbol.receiver_type.is_some(),
            span,
            symbols,
            context,
        )?;
        return finish(config, index, values, pipeline, span, symbols);
    }
    let mut values = resolve_arguments(config, args, symbols, context)?;
    let symbol = symbols.get_interface(index, generic);
    super::environment::complete(
        config,
        &mut values,
        &symbol.params,
        symbol.environment,
        symbol.receiver_type.is_some(),
        span,
        symbols,
        context,
    )?;
    let index = if generic {
        infer_instance(
            config,
            index,
            values.iter().map(|(_, value)| value.ty),
            span,
            symbols,
            context,
        )?
    } else {
        index
    };
    finish(config, index, values, pipeline, span, symbols)
}

pub(in crate::ast) fn infer_instance(
    config: &mut Config,
    index: InterfaceIndex,
    values: impl ExactSizeIterator<Item = TypeIndex>,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<InterfaceIndex, EirError> {
    let symbol = symbols.get_interface(index, true).clone();
    let variadic = symbol.params.last().is_some_and(|(_, name)| name == "...");
    let fixed =
        symbol.params.len() - usize::from(variadic) + usize::from(symbol.receiver_type.is_some());
    if values.len() < fixed || (!variadic && values.len() != fixed) {
        return Err(illegal(
            config,
            IllegalUseError::ArgumentCountMismatch,
            span,
        ));
    }
    let mut bindings = HashMap::new();
    let expected = symbol.receiver_type.into_iter().chain(
        symbol
            .params
            .iter()
            .filter(|(_, name)| name != "...")
            .map(|(ty, _)| *ty),
    );
    for (expected, value) in expected.zip(values) {
        if symbol.receiver_type.is_some() && bindings.len() == symbol.generic_map.len() {
            break;
        }
        if !value.is_empty() && expected.is_integer(symbols) && value.is_integer(symbols) {
            continue;
        }
        infer_binding(
            config,
            expected,
            value,
            &mut bindings,
            &symbol.generic_map,
            span,
            symbols,
        )?;
    }
    for name in &symbol.generics {
        if !bindings.contains_key(&symbol.generic_map[name]) {
            return Err(illegal(
                config,
                IllegalUseError::GenericInferenceMissing { name: name.clone() },
                span,
            ));
        }
    }
    instantiate(config, index, &bindings, span, symbols, context)
}

fn infer_binding(
    config: &mut Config,
    expected: TypeIndex,
    actual: TypeIndex,
    bindings: &mut HashMap<crate::ast::GenericIndex, TypeIndex>,
    generics: &HashMap<String, crate::ast::GenericIndex>,
    span: Span,
    symbols: &mut dyn Resolution,
) -> Result<(), EirError> {
    if actual.is_empty() {
        return Err(illegal(
            config,
            IllegalUseError::ArgumentCountMismatch,
            span,
        ));
    }
    crate::infer::generics::infer(expected, actual, bindings, generics, symbols)
        .map_err(|error| illegal(config, error, span))
}

fn instantiate(
    config: &mut Config,
    index: InterfaceIndex,
    bindings: &HashMap<crate::ast::GenericIndex, TypeIndex>,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<InterfaceIndex, EirError> {
    let index = index.instantiation(
        config,
        bindings,
        symbols,
        context.and_then(|cx| cx.instantiation_actives()),
        span,
    );
    if config.is_poisoned() || index.is_empty() {
        Err(EirError { span })
    } else {
        Ok(index)
    }
}

fn resolve_arguments(
    config: &mut Config,
    args: Vec<Spanned<TempExpr>>,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<Vec<(Span, ResolvedOperand)>, EirError> {
    args.into_iter()
        .map(|arg| {
            let span = arg.1;
            resolve(config, arg, symbols, context).map(|value| (span, value))
        })
        .collect()
}

fn finish(
    config: &mut Config,
    index: InterfaceIndex,
    args: Vec<(Span, ResolvedOperand)>,
    pipeline: bool,
    span: Span,
    symbols: &dyn Resolution,
) -> Result<ResolvedOperand, EirError> {
    let symbol = symbols.get_interface_regular(index);
    if symbol
        .attributes
        .iter()
        .any(|attribute| matches!(attribute, FuncAttribute::Interrupt(_)))
    {
        return Err(illegal(config, IllegalUseError::InterruptCall, span));
    }
    let variadic = symbol.params.last().is_some_and(|(_, name)| name == "...");
    let fixed =
        symbol.params.len() - usize::from(variadic) + usize::from(symbol.receiver_type.is_some());
    if args.len() < fixed || (!variadic && args.len() != fixed) {
        return Err(illegal(
            config,
            IllegalUseError::ArgumentCountMismatch,
            span,
        ));
    }
    call::check_async_transfer(config, symbol.ret_type, &args, symbols, span)?;
    let parameters = args
        .iter()
        .skip(usize::from(symbol.receiver_type.is_some()))
        .zip(&symbol.params)
        .filter(|(_, (_, name))| name != "...")
        .map(|((span, _), (_, name))| (*span, name.clone()))
        .collect();
    let mut types = symbol.receiver_type.into_iter().chain(
        symbol
            .params
            .iter()
            .filter(|(_, name)| name != "...")
            .map(|(ty, _)| *ty),
    );
    let values = args
        .into_iter()
        .map(|(at, value)| match types.next() {
            Some(ty) => call::argument(config, value, ty, at, span, symbols),
            None => value.into_input(at),
        })
        .collect::<Result<Vec<_>, _>>()?;
    let result_type = symbol.ret_type;
    if let Some(semantic) = &config.semantic {
        semantic
            .borrow_mut()
            .push(crate::ast::semantic::Occurrence {
                symbol: Some(symbol.name.clone()),
                span,
                ty: crate::ast::semantic::function_signature(
                    &symbol.name,
                    false,
                    &symbol.generics,
                    &symbol.params,
                    result_type,
                    symbols,
                ),
                kind: "method",
                definition: Some((index.file_id(), symbol.span)),
                parameters,
            });
    }
    Ok(ResolvedOperand::value(
        OperandSource::Call {
            result_type,
            callee: Callee::Interface(index),
            pipeline,
            values,
            span,
        },
        result_type.unwrap_or_else(TypeIndex::empty),
    ))
}
