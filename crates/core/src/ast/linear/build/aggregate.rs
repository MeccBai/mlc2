use super::*;
use crate::ast::types::{
    CompileType, ListType, TypeContext, UnionType, base_type::DataType, resolve_type,
};
use crate::diagnostic::error::ResolveError;
use crate::infer::numeric::{
    Conversion, changes_number, deferred_conversion, initialize_literal, is_numeric as numeric,
    runtime_conversion,
};
use crate::parser::out::TempType;

pub(super) fn array(
    config: &mut Config,
    values: Vec<Spanned<TempExpr>>,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    let values = expand::list(config, values, symbols, context)?;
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
    let values = expand::list(config, values, symbols, context)?;
    let CompileType::List(list) = symbols.get_type(owner).unqualified(symbols) else {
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
        let child = resolve_as(config, value, element, symbols, context)?;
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
    let values = expand::list(config, values, symbols, context)?;
    let application = expected.and_then(|ty| crate::infer::application(ty, symbols));
    use crate::ast::types::unit_type::tuple;
    let template = match &target {
        Some((TempType::Path(path), _)) if tuple::is_tuple(config, path, symbols) => {
            if values.is_empty() {
                let owner = tuple::empty(symbols);
                return initialize_as(config, owner, true, values, span, symbols, context);
            }
            Some(tuple::template(symbols, values.len()))
        }
        Some((TempType::Path(path), _)) => crate::ast::symbols::resolver::generic_unit(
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
        return initialize_as(
            config,
            owner,
            target.is_some(),
            values,
            span,
            symbols,
            context,
        );
    }
    if let Some(index) = template {
        let unit = symbols.get_generic_unit(index).clone();
        if unit.variant.is_none() && unit.const_generics.is_empty() && unit.resource.is_none() {
            if unit.members.len() != values.len() {
                return Err(field_count(config, unit.members.len(), values.len(), span));
            }
            let children = children(config, values, symbols, context)?;
            let bindings = crate::infer::aggregate_bindings(
                config,
                &unit,
                children.iter().map(|(at, child)| (*at, child.ty)),
                span,
                symbols,
            )?;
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
    initialize_as(config, owner, true, values, span, symbols, context)
}

fn unit_fields(
    config: &mut Config,
    owner: TypeIndex,
    span: Span,
    symbols: &dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<Vec<TypeIndex>, EirError> {
    let CompileType::Unit(unit) = symbols.get_type(owner).unqualified(symbols) else {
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

fn initialize_as(
    config: &mut Config,
    owner: TypeIndex,
    named: bool,
    values: Vec<Spanned<TempExpr>>,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    match symbols.get_type(owner).unqualified(symbols) {
        CompileType::Unit(unit) if unit.dispatch.is_some() => {
            return Err(illegal(
                config,
                IllegalUseError::MemberAccessViolation,
                span,
            ));
        }
        CompileType::Unit(unit) if unit.variant.is_some() => {
            let candidates = unit.variant.as_ref().unwrap().candidates.clone();
            let children = if named
                && let [child] = values.as_slice()
                && let Some(ty) = union_target(config, &child.0, &candidates, symbols)
            {
                let child = values.into_iter().next().unwrap();
                vec![(child.1, resolve_as(config, child, ty, symbols, context)?)]
            } else {
                children(config, values, symbols, context)?
            };
            union(config, owner, &candidates, children, span, symbols)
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
                    resolve_as(config, value, *ty, symbols, context).map(|operand| (at, operand))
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
            let value = resolve_as(config, value, target, symbols, context)?;
            let (payload, constant) = prepare(config, value, target, child_span, symbols)?;
            let mut operand =
                ResolvedOperand::value(OperandSource::Prepared(Box::new(payload), span), owner);
            operand.constant = constant;
            Ok(operand)
        }
        _ => Err(illegal(config, IllegalUseError::InvalidAssignment, span)),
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

// Narrow only by the written constructor, never by instantiating alternatives.
pub(super) fn union_target(
    config: &Config,
    expr: &TempExpr,
    candidates: &[TypeIndex],
    symbols: &dyn Resolution,
) -> Option<TypeIndex> {
    use crate::parser::out::TempCallee;
    let segments = match expr {
        TempExpr::Group(inner) => return union_target(config, &inner.0, candidates, symbols),
        TempExpr::Init {
            target: Some((TempType::Path(path), _)),
            ..
        } => path.segments.as_slice(),
        TempExpr::Call {
            callee: TempCallee::Expr(callee),
            ..
        } => {
            let TempExpr::Path(path) = &callee.0 else {
                return None;
            };
            path.segments.split_last()?.1
        }
        _ => return None,
    };
    if segments.is_empty() {
        return None;
    }
    let template =
        crate::ast::symbols::resolver::generic_unit(config, &segments.join("::"), symbols);
    match crate::infer::union_template(template, candidates, symbols) {
        crate::infer::UnionTemplate::Unique(tag) => Some(candidates[tag]),
        _ => None,
    }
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
    let (index, candidate) = candidate_for(child.ty, candidates, symbols).ok_or_else(|| {
        invalid(
            config,
            "Initializer type is not a union candidate; use an explicit cast if necessary",
        )
    })?;
    wrap_candidate(
        config, owner, index, candidate, child, child_span, span, symbols,
    )
}

// Compare only the direct members. Numeric promotion and reference weakening
// must never select a different tag or trigger recursive injection.
fn candidate_for(
    actual: TypeIndex,
    candidates: &[TypeIndex],
    symbols: &dyn Resolution,
) -> Option<(usize, TypeIndex)> {
    if actual.is_empty() {
        return None;
    }
    let source = symbols.get_type(actual).without_immutability(symbols);
    candidates.iter().copied().enumerate().find(|(_, id)| {
        let ty = symbols.get_type(*id).without_immutability(symbols);
        std::ptr::eq(source, ty) || source.format(symbols) == ty.format(symbols)
    })
}

fn wrap_candidate(
    config: &mut Config,
    owner: TypeIndex,
    index: usize,
    candidate: TypeIndex,
    child: ResolvedOperand,
    child_span: Span,
    span: Span,
    symbols: &dyn Resolution,
) -> Result<ResolvedOperand, EirError> {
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
    if let CompileType::Unit(unit) = symbols.get_type(target).unqualified(symbols)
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
        if handle.is_ref(symbols) && value.ty.is_empty() {
            // Only a resource binding can translate null into its empty handle.
            value = scalar_constant(
                ConstValue {
                    ty: handle,
                    value: "0".into(),
                },
                span,
            );
        } else if handle.is_ref(symbols) {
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
    if changes_number(value.ty, target, symbols)
        && let Some(recipe) = &value.constant
        && !recipe.is_inline()
    {
        if config.ctfe_worker && deferred_conversion(value.ty, target, symbols) {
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
    if !target.is_empty()
        && !value.ty.is_empty()
        && let CompileType::Unit(unit) = symbols.get_type(target).unqualified(symbols)
        && let Some(variant) = &unit.variant
        && target.unqualified_index(symbols) != value.ty.unqualified_index(symbols)
        && let Some((index, candidate)) = candidate_for(value.ty, &variant.candidates, symbols)
    {
        value = wrap_candidate(
            config,
            target.unqualified_index(symbols),
            index,
            candidate,
            value,
            span,
            span,
            symbols,
        )?;
    }
    let actual = value.ty;
    let mut constant = value.constant.take();
    let bound = value.is_binding_reference();
    let mut input = value.into_input(span)?;
    if let Some(dst) = crate::ast::dispatch::pointer(target, symbols)
        && let Some(src) = crate::ast::dispatch::pointer(actual, symbols)
        && (actual.unqualified_index(symbols) != target.unqualified_index(symbols)
            || (src.mutable && src.policy.is_none() && bound))
        && dst.accepts(src)
    {
        let CompileType::Unit(unit) = symbols.get_type(target).unqualified(symbols) else {
            unreachable!()
        };
        let fields = unit
            .members
            .iter()
            .enumerate()
            .map(|(i, f)| (i, f.member_type))
            .collect();
        input.transfer =
            super::super::operands::transfer(&input.source, actual, Some(target), symbols);
        let reborrow = dst.policy.is_none().then_some(dst.mutable);
        let source = OperandSource::Repack {
            source: Box::new(input),
            owner: actual,
            target,
            reborrow,
            fields,
            extra: None,
            span,
        };
        return Ok((
            OperandInput {
                source,
                target: Some(target),
                transfer: None,
            },
            None,
        ));
    }
    if changes_number(actual, target, symbols)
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
        } if matches!(symbols.get_type(target).unqualified(symbols), CompileType::List(list)
                if list.length >= value.len() && matches!(symbols.get_type(list.element_type).unqualified(symbols),
                    CompileType::Base(base) if base.data_type() == crate::ast::types::base_type::DataType::Integer && base.bits() == 8 && base.signed())) =>
        {
            *expected = Some(target);
            let CompileType::List(list) = symbols.get_type(target).unqualified(symbols) else {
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
        } if literal.ty.is_empty() => {
            return Err(illegal(
                config,
                IllegalUseError::TypeMismatched {
                    expected: target.format(symbols),
                    found: "null".into(),
                },
                span,
            ));
        }

        OperandSource::Result {
            value: ExprResult::Const { literal, .. },
            ..
        } if numeric(actual, symbols) && numeric(target, symbols) => {
            *literal = initialize_literal(literal, actual, target, symbols)
                .map_err(|error| illegal(config, error, span))?;
            constant = Some(ConstantValue::Immediate(ConstantData::Scalar(
                literal.clone(),
            )));
        }
        _ => {
            if let Conversion::Numeric = runtime_conversion(actual, target, symbols)
                .map_err(|error| illegal(config, error, span))?
            {
                constant =
                    constant.map(|value| ConstantValue::ConvertScalar(Box::new(value), target));
            }
        }
    }
    input.transfer = super::super::operands::transfer(&input.source, actual, Some(target), symbols);
    input.target = Some(target);
    Ok((input, constant))
}
