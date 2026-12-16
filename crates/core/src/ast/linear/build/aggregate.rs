use super::*;
use crate::ast::types::{
    CompileType, ListType, TypeContext, UnionType, base_type::DataType, resolve_type,
};
use crate::diagnostic::error::ResolveError;
use crate::parser::out::TempType;

pub(super) fn array(
    config: &mut Config,
    values: Vec<Spanned<TempExpr>>,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    let values = children(config, values, symbols, context)?;
    let Some((_, first)) = values.first() else {
        config.submit_error(CompileError::Resolve(ResolveError::MissingType), span);
        return Err(EirError { span });
    };
    if first.ty.is_empty() {
        return Err(illegal(config, IllegalUseError::InvalidAssignment, span));
    }
    let element = first.ty.with_immutability(false, symbols);
    let list = ListType::new(element, values.len());
    let name = list.format(symbols);
    let owner = symbols
        .local_mut()
        .types
        .insert(name, CompileType::List(list));
    let fields = vec![element; values.len()];
    aggregate(config, owner, false, fields, values, span, symbols)
}

pub(in crate::ast) fn declared_array(
    config: &mut Config,
    owner: TypeIndex,
    values: Vec<Spanned<TempExpr>>,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    let CompileType::List(list) = symbols.get_type(owner).unqualified() else {
        unreachable!("declared array initializer has an array type");
    };
    let length = list.length;
    let element = list.element_type;
    if values.len() > length {
        return Err(illegal(
            config,
            IllegalUseError::TypeMismatched {
                expected: format!("at most {length} array elements"),
                found: format!("{} array elements", values.len()),
            },
            span,
        ));
    }
    if values.len() < length {
        if element.contains_function_pointer(symbols) {
            return Err(illegal(
                config,
                IllegalUseError::FunctionPointerRequiresInitializer,
                span,
            ));
        }
        config.submit_warning(
            crate::diagnostic::warning::Warning::ArrayInitializerZeroFilled {
                supplied: values.len(),
                length,
            },
            span,
        );
    }
    let mut resolved = Vec::with_capacity(values.len());
    for value in values {
        let child_span = value.1;
        let child = contextual_child(config, value, element, symbols, context)?;
        resolved.push((child_span, child));
    }
    let fields = vec![element; resolved.len()];
    aggregate(config, owner, false, fields, resolved, span, symbols)
}

pub(super) fn initializer(
    config: &mut Config,
    target: Option<Spanned<TempType>>,
    expected: Option<TypeIndex>,
    values: Vec<Spanned<TempExpr>>,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    let application = expected.and_then(|ty| match symbols.get_type(ty).unqualified() {
        CompileType::Unit(unit) => unit.application.as_ref().map(|app| app.template),
        _ => None,
    });
    let template = match &target {
        Some((TempType::Path(path), _)) => crate::infer::resolve::generic_unit(
            config,
            &crate::ast::symbol_name::SymbolName::path(&path.segments),
            symbols,
        ),
        None => application,
        _ => None,
    };
    if let Some(owner) = expected
        && (target.is_none() || (template.is_some() && template == application))
        && !symbols.get_type(owner).is_generic(symbols)
    {
        return initialize_as(config, owner, values, span, symbols, context);
    }
    if let Some(index) = template {
        let unit = symbols.get_generic_unit(index).clone();
        if unit.variant.is_none() && unit.const_generics.is_empty() && unit.resource.is_none() {
            if unit.members.len() != values.len() {
                return Err(field_count(config, unit.members.len(), values.len(), span));
            }
            let children = children(config, values, symbols, context)?;
            let mut bindings = std::collections::HashMap::new();
            for (member, (at, child)) in unit.members.iter().zip(&children) {
                if child.ty.is_empty() {
                    return Err(illegal(config, IllegalUseError::CannotInferType, *at));
                }
                if symbols.get_type(member.member_type).is_generic(symbols) {
                    crate::infer::generics::infer(
                        member.member_type,
                        child.ty,
                        &mut bindings,
                        &unit.generic_map,
                        symbols,
                    )
                    .map_err(|e| illegal(config, e, *at))?;
                }
            }
            for name in &unit.generics {
                if !bindings.contains_key(&unit.generic_map[name]) {
                    return Err(illegal(
                        config,
                        IllegalUseError::GenericInferenceMissing { name: name.clone() },
                        span,
                    ));
                }
            }
            let owner = unit
                .instantiation(
                    config,
                    &bindings,
                    symbols,
                    context.and_then(|ctx| ctx.instantiation_actives()),
                    span,
                )
                .ok_or(EirError { span })?;
            let fields = unit_fields(config, owner, span, symbols, context)?;
            return aggregate(config, owner, true, fields, children, span, symbols);
        }
    }
    let Some(target) = target else {
        config.submit_error(CompileError::Resolve(ResolveError::MissingType), span);
        return Err(EirError { span });
    };
    let owner = resolve_type(
        config,
        target,
        symbols,
        context.map(|ctx| ctx as &dyn TypeContext),
    )
    .ok_or(EirError { span })?;
    initialize_as(config, owner, values, span, symbols, context)
}

fn unit_fields(
    config: &mut Config,
    owner: TypeIndex,
    span: Span,
    symbols: &dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<Vec<TypeIndex>, EirError> {
    let CompileType::Unit(unit) = symbols.get_type(owner).unqualified() else {
        return Err(EirError { span });
    };
    if let Some(member) = unit.members.iter().find(|member| !member.public)
        && !matches!(context.map(StatementContext::belong), Some(EnumBool::True(index))
                    if symbols.get_interface_regular(*index).owner.type_check(false, &owner, symbols))
    {
        return Err(illegal(
            config,
            IllegalUseError::PrivateUnitInitializer {
                unit: unit.format(),
                member: member.name.clone(),
            },
            span,
        ));
    }
    let fields: Vec<_> = unit
        .members
        .iter()
        .map(|member| member.member_type)
        .collect();
    Ok(fields)
}

pub(super) fn initialize_as(
    config: &mut Config,
    owner: TypeIndex,
    values: Vec<Spanned<TempExpr>>,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    match symbols.get_type(owner).unqualified() {
        CompileType::Unit(unit) if unit.variant.is_some() => {
            let candidates = unit.variant.as_ref().unwrap().candidates.clone();
            let values = children(config, values, symbols, context)?;
            union(config, owner, &candidates, values, span, symbols)
        }
        CompileType::Unit(_) => {
            let fields = unit_fields(config, owner, span, symbols, context)?;
            if fields.len() != values.len() {
                return Err(field_count(config, fields.len(), values.len(), span));
            }
            let values = values
                .into_iter()
                .zip(&fields)
                .map(|(value, ty)| {
                    let at = value.1;
                    contextual_child(config, value, *ty, symbols, context)
                        .map(|operand| (at, operand))
                })
                .collect::<Result<Vec<_>, _>>()?;
            aggregate(config, owner, true, fields, values, span, symbols)
        }
        CompileType::List(list) => {
            if !values.is_empty() {
                return Err(illegal(
                    config,
                    IllegalUseError::ArrayInitializerRequiresBrackets,
                    span,
                ));
            }
            if list.length > 0 && list.element_type.contains_function_pointer(symbols) {
                return Err(illegal(
                    config,
                    IllegalUseError::FunctionPointerRequiresInitializer,
                    span,
                ));
            }
            aggregate(config, owner, false, Vec::new(), Vec::new(), span, symbols)
        }
        CompileType::Enum(enumeration) if values.len() == 1 => {
            let target = enumeration.underlying;
            let value = values.into_iter().next().unwrap();
            let child_span = value.1;
            let value = contextual_child(config, value, target, symbols, context)?;
            let (payload, constant) = prepare(config, value, target, child_span, symbols)?;
            let mut operand =
                ResolvedOperand::value(OperandSource::Prepared(Box::new(payload), span), owner);
            operand.constant = constant;
            Ok(operand)
        }
        _ => Err(illegal(config, IllegalUseError::InvalidAssignment, span)),
    }
}

fn contextual_child(
    config: &mut Config,
    child: Spanned<TempExpr>,
    target: TypeIndex,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    let (expr, span) = child;
    match expr {
        TempExpr::Array(values)
            if matches!(symbols.get_type(target).unqualified(), CompileType::List(_)) =>
        {
            declared_array(config, target, values, span, symbols, context)
        }
        expr => resolve_as(config, (expr, span), target, symbols, context),
    }
}

fn field_count(config: &mut Config, expected: usize, found: usize, span: Span) -> EirError {
    illegal(
        config,
        IllegalUseError::TypeMismatched {
            expected: format!("{expected} initializer fields"),
            found: format!("{found} initializer fields"),
        },
        span,
    )
}

type Child = (Span, ResolvedOperand);

fn children(
    config: &mut Config,
    values: Vec<Spanned<TempExpr>>,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<Vec<Child>, EirError> {
    values
        .into_iter()
        .map(|value| {
            let span = value.1;
            resolve(config, value, symbols, context).map(|value| (span, value))
        })
        .collect()
}

fn aggregate(
    config: &mut Config,
    owner: TypeIndex,
    structure: bool,
    fields: Vec<TypeIndex>,
    children: Vec<Child>,
    span: Span,
    symbols: &dyn Resolution,
) -> Result<ResolvedOperand, EirError> {
    if fields.len() != children.len() {
        return Err(field_count(config, fields.len(), children.len(), span));
    }
    let (values, constants): (Vec<_>, Vec<_>) = children
        .into_iter()
        .zip(fields)
        .map(|((span, child), field)| prepare(config, child, field, span, symbols))
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .unzip();
    crate::ast::semantic::value(config, symbols, span, owner, "variable", None);
    let mut operand = ResolvedOperand::value(
        OperandSource::Aggregate {
            owner,
            structure,
            values,
            span,
        },
        owner,
    );
    operand.initializer = true;
    operand.constant = constants
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .map(|values| ConstantValue::Aggregate(owner, structure, values));
    Ok(operand)
}

fn union(
    config: &mut Config,
    owner: TypeIndex,
    candidates: &[TypeIndex],
    mut children: Vec<Child>,
    span: Span,
    symbols: &dyn Resolution,
) -> Result<ResolvedOperand, EirError> {
    let invalid = |config, reason: &str| {
        illegal(
            config,
            IllegalUseError::InvalidUnion {
                reason: reason.into(),
            },
            span,
        )
    };
    if children.len() != 1 {
        return Err(invalid(
            config,
            "Union construction requires exactly one candidate value",
        ));
    }
    let (child_span, child) = children.pop().unwrap();
    if child.ty.is_empty() {
        return Err(invalid(
            config,
            "Union construction requires a candidate value",
        ));
    }
    let source = symbols
        .get_type(child.ty)
        .without_immutability()
        .format(symbols);
    let (index, candidate) = candidates
        .iter()
        .copied()
        .enumerate()
        .find(|(_, candidate)| {
            symbols
                .get_type(*candidate)
                .without_immutability()
                .format(symbols)
                == source
        })
        .ok_or_else(|| {
            invalid(
                config,
                "Initializer type is not a union candidate; use an explicit cast if necessary",
            )
        })?;
    let (payload, _) = prepare(config, child, candidate, child_span, symbols)?;
    crate::ast::semantic::value(config, symbols, span, owner, "variable", None);
    let mut operand = ResolvedOperand::value(
        OperandSource::Union {
            owner,
            tag: UnionType::tag_for_index(index),
            payload: Box::new(payload),
            span,
        },
        owner,
    );
    operand.initializer = true;
    Ok(operand)
}

pub(in crate::ast) fn prepare_binding(
    config: &mut Config,
    mut value: ResolvedOperand,
    target: TypeIndex,
    span: Span,
    symbols: &dyn Resolution,
) -> Result<(OperandInput, Option<ConstantValue>), EirError> {
    if let CompileType::Unit(unit) = symbols.get_type(target).unqualified()
        && unit.resource.is_some()
        && !value.ty.has_res(symbols)
        && (!value.ty.is_empty()
            || matches!(
                &value.source,
                Some(OperandSource::Result {
                    value: ExprResult::Const { .. },
                    ..
                })
            ))
    {
        let handle = unit.members[0].member_type;
        if handle.is_ref(symbols) && !value.ty.is_empty() {
            use crate::parser::out::FfiPolicy;
            let ffi = &unit.resource.as_ref().unwrap().declaration.ffi;
            let foreign = match &value.source {
                Some(OperandSource::Call {
                    callee: super::super::Callee::Function(index),
                    ..
                }) => symbols
                    .get_function_regular(*index)
                    .attributes
                    .contains(&crate::ast::attribute::FuncAttribute::Ffi),
                Some(
                    OperandSource::Unary {
                        op: Operator::AddressOf | Operator::MutOf,
                        ..
                    }
                    | OperandSource::Call {
                        callee: super::super::Callee::Interface(_),
                        ..
                    }
                    | OperandSource::Intrinsic { .. },
                ) => false,
                _ => {
                    return Err(illegal(
                        config,
                        IllegalUseError::ResourceReferenceSource,
                        span,
                    ));
                }
            };
            match (ffi, foreign) {
                (FfiPolicy::Deny, true) => {
                    return Err(illegal(config, IllegalUseError::ResourceFfiDenied, span));
                }
                (FfiPolicy::Only, false) => {
                    return Err(illegal(
                        config,
                        IllegalUseError::ExpectedForeignResult,
                        span,
                    ));
                }
                _ => {}
            }
        }
        value = aggregate(
            config,
            target,
            true,
            vec![handle],
            vec![(span, value)],
            span,
            symbols,
        )?;
    }
    if numeric(value.ty, symbols)
        && numeric(target, symbols)
        && symbols.get_type(value.ty).unqualified() != symbols.get_type(target).unqualified()
        && let Some(recipe) = &value.constant
        && !recipe.is_inline()
    {
        if config.ctfe_worker
            && !target.type_check(true, &value.ty, symbols)
            && !float_narrows(value.ty, target, symbols)
        {
            // The host validates this constant once the worker returns its value.
            let recipe = ConstantValue::ConvertScalar(Box::new(recipe.clone()), target);
            let input = value.into_input(span)?;
            return Ok((
                OperandInput {
                    source: OperandSource::Intrinsic {
                        result_type: Some(target),
                        op: super::super::Intrinsic::Cast { target },
                        values: vec![input],
                        span,
                    },
                    target: Some(target),
                    transfer: None,
                },
                Some(recipe),
            ));
        }
        if let Some(literal) = recipe.clone().scalar(config, symbols) {
            value = scalar_constant(literal, span);
        }
    }
    if config.is_poisoned() {
        return Err(EirError { span });
    }
    prepare(config, value, target, span, symbols)
}

pub(in crate::ast) fn prepare(
    config: &mut Config,
    mut value: ResolvedOperand,
    target: TypeIndex,
    span: Span,
    symbols: &dyn Resolution,
) -> Result<(OperandInput, Option<ConstantValue>), EirError> {
    let actual = value.ty;
    let mut constant = value.constant.take();
    let mut input = value.into_input(span)?;
    if numeric(actual, symbols)
        && numeric(target, symbols)
        && symbols.get_type(actual).unqualified() != symbols.get_type(target).unqualified()
        && !matches!(
            input.source,
            OperandSource::Result {
                value: ExprResult::Const { .. },
                ..
            }
        )
        && let Some(recipe) = &constant
        && recipe.is_inline()
        && let Some(literal) = recipe.clone().scalar(config, symbols)
    {
        input.source = OperandSource::Result {
            value: ExprResult::Const { literal, span },
            span,
        };
    }
    match &mut input.source {
        OperandSource::String {
            value, expected, ..
        } if matches!(symbols.get_type(target).unqualified(), CompileType::List(list)
                if list.length >= value.len() && matches!(symbols.get_type(list.element_type).unqualified(),
                    CompileType::Base(base) if base.data_type() == crate::ast::types::base_type::DataType::Integer && base.bits() == 8 && base.signed())) =>
        {
            *expected = Some(target);
            let CompileType::List(list) = symbols.get_type(target).unqualified() else {
                unreachable!()
            };
            let ty = list.element_type;
            let values = value
                .bytes()
                .map(|byte| {
                    ConstantData::Scalar(ConstValue {
                        ty,
                        value: (byte as i8).to_string(),
                    })
                })
                .collect();
            constant = Some(ConstantValue::Immediate(ConstantData::Array {
                ty: target,
                values,
            }));
        }
        OperandSource::Todo { result_type, .. } => *result_type = Some(target),
        OperandSource::Result {
            value: ExprResult::Const { literal, .. },
            ..
        } if literal.ty.is_empty()
            && matches!(symbols.get_type(target).unqualified(), CompileType::Ref(r) if !r.ownership) =>
        {
            literal.ty = target;
            literal.value = "0".into();
            constant = Some(ConstantValue::Immediate(ConstantData::Scalar(
                literal.clone(),
            )));
        }

        OperandSource::Result {
            value: ExprResult::Const { literal, .. },
            ..
        } if numeric(actual, symbols) && numeric(target, symbols) => {
            if actual.is_integer(symbols)
                && target.is_integer(symbols)
                && let Ok(number) = literal.value.parse::<i128>()
                && !crate::infer::constant_value::check_integer_range(
                    number, target, config, symbols, span,
                )
            {
                return Err(EirError { span });
            }
            if float_narrows(actual, target, symbols) {
                return Err(illegal(
                    config,
                    IllegalUseError::TypeMismatched {
                        expected: target.format(symbols),
                        found: actual.format(symbols),
                    },
                    span,
                ));
            }
            *literal = crate::infer::numeric::normalize_scalar(literal, target, symbols)
                .ok_or_else(|| {
                    illegal(
                        config,
                        IllegalUseError::NumericConstantLoss {
                            target: target.format(symbols),
                        },
                        span,
                    )
                })?;
            constant = Some(ConstantValue::Immediate(ConstantData::Scalar(
                literal.clone(),
            )));
        }
        _ if actual.is_empty() || !target.type_check(true, &actual, symbols) => {
            return Err(illegal(
                config,
                IllegalUseError::TypeMismatched {
                    expected: target.format(symbols),
                    found: if actual.is_empty() {
                        "void".into()
                    } else {
                        actual.format(symbols)
                    },
                },
                span,
            ));
        }
        _ => {
            if actual != target && numeric(actual, symbols) && numeric(target, symbols) {
                constant =
                    constant.map(|value| ConstantValue::ConvertScalar(Box::new(value), target));
            }
        }
    }
    input.transfer = super::super::operands::transfer(&input.source, actual, Some(target), symbols);
    input.target = Some(target);
    Ok((input, constant))
}

fn float_narrows(actual: TypeIndex, target: TypeIndex, symbols: &dyn Resolution) -> bool {
    matches!(
        (symbols.get_type(actual).unqualified(), symbols.get_type(target).unqualified()),
        (CompileType::Base(from), CompileType::Base(to))
            if from.data_type() == DataType::Float && to.data_type() == DataType::Float && from.bits() > to.bits()
    )
}

fn numeric(ty: TypeIndex, symbols: &dyn Resolution) -> bool {
    use crate::ast::types::base_type::DataType;
    !ty.is_empty()
        && matches!(symbols.get_type(ty).unqualified(), CompileType::Base(base)
        if matches!(base.data_type(), DataType::Integer | DataType::Float))
}
