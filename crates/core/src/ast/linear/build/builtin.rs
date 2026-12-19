use super::*;
use crate::ast::{
    builtins::{Builtin, BuiltinDefinition, FUNCTIONS, lookup},
    linear::{Callee, Intrinsic},
    symbols::PathSymbol,
    types::{CompileType, FunctionType, RefType, TypeContext, base_type::DataType, resolve_type},
};
use crate::parser::out::{TempPath, TempType};

pub(super) fn definition(
    config: &Config,
    path: &TempPath,
    explicit: bool,
    symbols: &dyn Resolution,
    context: Option<&StatementContext>,
) -> Option<(Option<crate::ast::FuncIndex>, &'static BuiltinDefinition)> {
    let resolved = symbols.resolve_path(config, path, context);
    if !explicit && matches!(resolved, Some(PathSymbol::Variable(_))) {
        return None;
    }
    let name = path.segments.join("::");
    if (path.segments.len() == 1 || path.segments.first().is_some_and(|part| part == "str"))
        && let Some(definition) = lookup(&name)
    {
        return Some((None, definition));
    }
    let PathSymbol::Function { index, generic } = resolved? else {
        return None;
    };
    let kind = symbols.get_function(index, generic).builtin()?;
    Some((Some(index), FUNCTIONS.iter().find(|d| d.kind == kind)?))
}

pub(super) fn function_address(
    config: &mut Config,
    generics: Vec<Spanned<TempType>>,
    args: Vec<Spanned<TempExpr>>,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    let [arg]: [_; 1] = args
        .try_into()
        .map_err(|_| illegal(config, IllegalUseError::ArgumentCountMismatch, span))?;
    let (TempExpr::Path(path), arg_span) = arg else {
        return Err(illegal(config, IllegalUseError::SymbolNotCallable, span));
    };
    let Some(PathSymbol::Function { mut index, generic }) =
        symbols.resolve_path(config, &path, context)
    else {
        return Err(illegal(
            config,
            IllegalUseError::SymbolNotCallable,
            arg_span,
        ));
    };
    let symbol = symbols.get_function(index, generic).clone();
    if symbol.constant {
        return Err(illegal(
            config,
            IllegalUseError::ConstantEvaluation {
                reason: "cannot take the address of a const function".into(),
            },
            arg_span,
        ));
    }
    if symbol.builtin().is_some() {
        return Err(illegal(
            config,
            IllegalUseError::UnsupportedSymbolValue,
            arg_span,
        ));
    }
    if generic {
        index = super::call::instantiate_explicit(config, index, generics, span, symbols, context)?;
    } else if !generics.is_empty() {
        return Err(illegal(config, IllegalUseError::GenericCountMismatch, span));
    }
    let signature = FunctionType::new(index, symbols.get_function_regular(index));
    let name = signature.format(symbols);
    let ty = symbols
        .local_mut()
        .types
        .insert(name, CompileType::Function(signature));
    Ok(ResolvedOperand::value(
        OperandSource::FunctionAddress {
            function: index,
            ty,
            span,
        },
        ty,
    ))
}

fn type_argument(
    config: &mut Config,
    ty: Spanned<TempType>,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<TypeIndex, EirError> {
    let span = ty.1;
    resolve_type(
        config,
        ty,
        symbols,
        context.map(|ctx| ctx as &dyn TypeContext),
    )
    .ok_or(EirError { span })
}

pub(super) fn resolve_builtin(
    config: &mut Config,
    index: Option<crate::ast::FuncIndex>,
    definition: &BuiltinDefinition,
    types: Vec<Spanned<TempType>>,
    args: Vec<Spanned<TempExpr>>,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    let kind = definition.kind;
    if matches!(kind, Builtin::VPtr | Builtin::VMutPtr | Builtin::ResVPtr) && types.is_empty() {
        return super::dispatch::construct(config, kind, args, span, symbols, context);
    }
    if matches!(
        kind,
        Builtin::VTable | Builtin::ResVTable | Builtin::VPtr | Builtin::VMutPtr | Builtin::ResVPtr
    ) {
        return Err(illegal(
            config,
            IllegalUseError::InvalidBuiltinArgument {
                name: definition.name.into(),
            },
            span,
        ));
    }
    if definition.requires_unsafe {
        call::require_unsafe(config, symbols, context, definition.name, span)?;
    }
    if types.len() != definition.type_arguments
        && !(types.is_empty() && matches!(kind, Builtin::UnsafeCreate | Builtin::UnsafeDelete))
    {
        return Err(illegal(config, IllegalUseError::GenericCountMismatch, span));
    }
    let target = types
        .into_iter()
        .next()
        .map(|ty| type_argument(config, ty, symbols, context))
        .transpose()?;
    if args.len() != definition.arguments {
        return Err(illegal(
            config,
            IllegalUseError::ArgumentCountMismatch,
            span,
        ));
    }
    let invalid = |config: &mut Config| {
        illegal(
            config,
            IllegalUseError::InvalidBuiltinArgument {
                name: definition.name.into(),
            },
            span,
        )
    };
    let str_type = symbols.local_type("str").expect("native str");
    let uintptr = symbols.get_base(
        DataType::Integer,
        config.target_layout().ptr_size * 8,
        false,
    );
    match kind {
        Builtin::IsDebug => return Ok(boolean_constant(!config.release_build, span, symbols)),
        Builtin::HostOs => {
            let value = match mlc_manifest::System::host() {
                mlc_manifest::System::Windows => "0",
                mlc_manifest::System::Linux => "1",
                mlc_manifest::System::Macos => "2",
            };
            let ty = symbols
                .get_function_regular(
                    index.expect("host_os is resolved through the builtin module"),
                )
                .ret_type
                .expect("host_os returns an enum");
            return Ok(scalar_constant(
                ConstValue {
                    ty,
                    value: value.into(),
                },
                span,
            ));
        }
        Builtin::Size => {
            let target = target.expect("size type argument");
            if target.is_empty() || symbols.get_type(target).is_generic(symbols) {
                return Err(invalid(config));
            }
            let value = target.size(symbols).to_string();
            return Ok(scalar_constant(ConstValue { ty: uintptr, value }, span));
        }
        Builtin::SourceLocation => return Ok(string(location(config, span, true), str_type, span)),
        Builtin::Todo => {
            let ty = symbols.get_base(DataType::Integer, 32, true);
            let message = format!("{}: not implemented (todo)", location(config, span, false));
            return Ok(ResolvedOperand::value(
                OperandSource::Todo {
                    message,
                    result_type: Some(ty),
                    span,
                },
                ty,
            ));
        }
        _ => {}
    }
    let mut operands = args
        .into_iter()
        .map(|arg| {
            let at = arg.1;
            resolve(config, arg, symbols, context).map(|value| (value, at))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if kind == Builtin::Abort {
        operands.push((string(location(config, span, true), str_type, span), span));
    }
    if operands.iter().any(|(value, _)| value.ty.is_empty()) {
        return Err(invalid(config));
    }
    if let Some(op) = kind.bit_operator() {
        return bit_operation(config, op, operands, span, symbols, invalid);
    }
    let source = operands[0].0.ty;
    let byte = symbols.get_base(DataType::Integer, 8, true);
    let length = symbols.get_base(DataType::Integer, 64, false);
    let mut targets = [None; 3];
    let (intrinsic, result_type) = match kind {
        Builtin::Atomic(op) => {
            let function = symbols.get_function_regular(index.expect("resolved atomic builtin"));
            let order = function.params.last().expect("atomic order parameter").0;
            return super::atomic::lower(config, op, order, operands, span, symbols);
        }
        Builtin::Abort
        | Builtin::Panic
        | Builtin::CtfePrint
        | Builtin::CtfePrintln
        | Builtin::CtfeError
        | Builtin::ConstCStr
        | Builtin::StrAsPtr
        | Builtin::StrLen
        | Builtin::StrFirstByte => {
            if !operands.iter().all(|(value, _)| {
                matches!(
                    symbols.get_type(value.ty).unqualified(symbols),
                    CompileType::Str
                )
            }) {
                return Err(invalid(config));
            }
            match kind {
                Builtin::Abort => (Some(Intrinsic::Abort), None),
                Builtin::Panic => (Some(Intrinsic::Panic), None),
                Builtin::CtfePrint | Builtin::CtfePrintln | Builtin::CtfeError => (None, None),
                Builtin::ConstCStr | Builtin::StrAsPtr => {
                    (Some(Intrinsic::StrPtr), Some(byte.make_ref(symbols, false)))
                }
                Builtin::StrLen => (Some(Intrinsic::StrLen), Some(length)),
                Builtin::StrFirstByte => (
                    Some(Intrinsic::StrFirstByte),
                    Some(symbols.get_base(DataType::Integer, 8, false)),
                ),
                _ => unreachable!(),
            }
        }
        Builtin::StrEq | Builtin::StrAt | Builtin::StrView | Builtin::StrMutView => {
            if !matches!(
                symbols.get_type(source).unqualified(symbols),
                CompileType::Str
            ) {
                return Err(invalid(config));
            }
            match kind {
                Builtin::StrEq => {
                    if !matches!(
                        symbols.get_type(operands[1].0.ty).unqualified(symbols),
                        CompileType::Str
                    ) {
                        return Err(invalid(config));
                    }
                    (
                        Some(Intrinsic::StrEq),
                        Some(symbols.get_base(DataType::Boolean, 1, false)),
                    )
                }
                Builtin::StrAt => {
                    targets[1] = Some(length);
                    (
                        Some(Intrinsic::StrAt),
                        Some(symbols.get_base(DataType::Integer, 8, false)),
                    )
                }
                Builtin::StrView | Builtin::StrMutView => {
                    let ty = if kind == Builtin::StrMutView {
                        if !symbols.get_type(source).is_mutable_str(symbols) {
                            return Err(invalid(config));
                        }
                        source.with_immutability(false, symbols)
                    } else {
                        str_type
                    };
                    targets[1] = Some(length);
                    targets[2] = Some(length);
                    (Some(Intrinsic::StrView), Some(ty))
                }
                _ => unreachable!(),
            }
        }
        Builtin::StrFromParts | Builtin::StrMutFromParts => {
            let mutable = kind == Builtin::StrMutFromParts;
            let pointer = byte.make_ref(symbols, mutable);
            if !pointer.type_check(true, &source, symbols) {
                return Err(invalid(config));
            }
            targets[1] = Some(length);
            let ty = if mutable {
                CompileType::mutable_str(symbols)
            } else {
                str_type
            };
            (Some(Intrinsic::StrFromParts), Some(ty))
        }
        Builtin::Address => {
            let target = target.expect("address target");
            if !source.is_integer(symbols)
                || target.has_res(symbols)
                || (operands[0].0.constant.is_none()
                    && !uintptr.type_check(false, &source, symbols))
            {
                return Err(invalid(config));
            }
            targets[0] = Some(uintptr);
            (
                Some(Intrinsic::Address { pointee: target }),
                Some(target.make_ref(symbols, true)),
            )
        }
        Builtin::GetAddr => {
            if !matches!(symbols.get_type(source).unqualified(symbols), CompileType::Ref(r) if !r.ownership)
                && !matches!(
                    symbols.get_type(source).unqualified(symbols),
                    CompileType::Function(_)
                )
            {
                return Err(invalid(config));
            }
            (Some(Intrinsic::Cast { target: uintptr }), Some(uintptr))
        }
        Builtin::Cast => {
            let target = target.expect("cast target");
            if !matches!(
                (
                    symbols.get_type(source).unqualified(symbols),
                    symbols.get_type(target).unqualified(symbols)
                ),
                (CompileType::Base(_), CompileType::Base(_))
            ) {
                return Err(invalid(config));
            }
            (
                Some(Intrinsic::Cast { target }),
                Some(target.with_immutability(false, symbols)),
            )
        }
        Builtin::UnsafeCreate => {
            let element_type = target.unwrap_or(source).with_immutability(false, symbols);
            if !element_type.type_check(false, &source, symbols)
                || source.is_ref(symbols)
                || source.is_async(symbols)
            {
                return Err(invalid(config));
            }
            if let Some(OperandSource::Aggregate {
                structure, values, ..
            }) = &mut operands[0].0.source
            {
                let ty = element_type.make_ref(symbols, true);
                return Ok(ResolvedOperand::value(
                    OperandSource::Intrinsic {
                        result_type: Some(ty),
                        op: Intrinsic::Create {
                            element_type,
                            aggregate: Some(*structure),
                        },
                        values: std::mem::take(values),
                        span,
                    },
                    ty,
                ));
            }
            targets[0] = Some(element_type);
            (
                Some(Intrinsic::Create {
                    element_type,
                    aggregate: None,
                }),
                Some(element_type.make_ref(symbols, true)),
            )
        }
        Builtin::Alloc | Builtin::NullAlloc => {
            let target = target.expect("allocation element type");
            if !source.is_integer(symbols) {
                return Err(invalid(config));
            }
            if kind == Builtin::Alloc && target.has_res(symbols) {
                return Err(illegal(
                    config,
                    IllegalUseError::ResourceAggregateUnsupported,
                    span,
                ));
            }
            if let Some(integer) = inline_integer(&operands[0].0, config, symbols)
                && !crate::constant_eval::check_integer_range(
                    integer,
                    uintptr,
                    config,
                    symbols,
                    operands[0].1,
                )
            {
                return Err(EirError { span });
            }
            let reference = RefType::new(target, 1, true).owned();
            let name = reference.format(symbols);
            let result = symbols
                .local_mut()
                .types
                .insert(name, CompileType::Ref(reference));
            (
                Some(Intrinsic::Alloc {
                    element_type: target,
                    null_init: kind == Builtin::NullAlloc,
                    raw: false,
                }),
                Some(result),
            )
        }
        Builtin::UnsafeDelete => {
            let CompileType::Ref(r) = symbols.get_type(source).unqualified(symbols) else {
                return Err(invalid(config));
            };
            if r.ownership
                || !r.mut_base
                || r.level != 1
                || target.is_some_and(|t| !t.type_check(false, &r.base, symbols))
            {
                return Err(invalid(config));
            }
            let element = r.base;
            let reference = RefType::new(element, 1, true).owned();
            let name = reference.format(symbols);
            let resource_type = symbols
                .local_mut()
                .types
                .insert(name, CompileType::Ref(reference));
            (
                Some(Intrinsic::Dealloc {
                    resource_type,
                    raw: true,
                }),
                None,
            )
        }
        Builtin::Dealloc => {
            let target = target.expect("deallocation element type");
            if !matches!(symbols.get_type(source).unqualified(symbols), CompileType::Ref(reference)
                if reference.ownership && reference.level == 1 && target.type_check(false, &reference.base, symbols))
            {
                return Err(invalid(config));
            }
            targets[0] = Some(source);
            (
                Some(Intrinsic::Dealloc {
                    resource_type: source,
                    raw: false,
                }),
                None,
            )
        }
        _ => unreachable!("handled special builtin"),
    };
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
        && let Some(literal) = recipe.clone().scalar(config, symbols)
    {
        return Ok(scalar_constant(literal, span));
    }
    let values = operands
        .into_iter()
        .zip(targets)
        .map(|((value, at), target)| {
            if let Some(target) = target {
                return aggregate::prepare(config, value, target, at, symbols)
                    .map(|(input, _)| input);
            }
            let bits = match kind {
                Builtin::Cast => Some(128),
                Builtin::Alloc | Builtin::NullAlloc => Some(64),
                _ => None,
            };
            if let Some(bits) = bits
                && let Some(integer) = inline_integer(&value, config, symbols)
                && i32::try_from(integer).is_err()
            {
                return Ok(OperandInput {
                    source: OperandSource::WideInt {
                        value: integer,
                        bits,
                        span: at,
                    },
                    target: None,
                    transfer: None,
                });
            }
            value.into_input(at)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let source = match intrinsic {
        Some(op) => OperandSource::Intrinsic {
            result_type,
            op,
            values,
            span,
        },
        None => OperandSource::Call {
            result_type,
            callee: Callee::Builtin(kind),
            values,
            pipeline: false,
            span,
        },
    };
    let mut result = ResolvedOperand::value(source, result_type.unwrap_or_else(TypeIndex::empty));
    result.constant = recipe;
    Ok(result)
}

fn inline_integer(
    value: &ResolvedOperand,
    config: &mut Config,
    symbols: &dyn Resolution,
) -> Option<i128> {
    if !value.ty.is_integer(symbols) {
        return None;
    }
    let recipe = value
        .constant
        .as_ref()
        .filter(|recipe| recipe.is_inline())?;
    recipe.clone().scalar(config, symbols)?.value.parse().ok()
}

fn bit_operation(
    config: &mut Config,
    op: Operator,
    operands: Vec<(ResolvedOperand, Span)>,
    span: Span,
    symbols: &mut dyn Resolution,
    invalid: impl Fn(&mut Config) -> EirError,
) -> Result<ResolvedOperand, EirError> {
    let mut bits = None;
    let mut sources = Vec::with_capacity(operands.len());
    let mut recipes = Vec::with_capacity(operands.len());
    let mut ty = TypeIndex::empty();
    for (value, at) in operands {
        let CompileType::Base(base) = symbols.get_type(value.ty).unqualified(symbols) else {
            return Err(invalid(config));
        };
        if bits.is_some_and(|bits| bits != base.bits()) {
            return Err(invalid(config));
        }
        bits = Some(base.bits());
        ty = operator_type(&Operator::BitPattern, value.ty, symbols).ty;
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
            && let Some(literal) = recipe.clone().scalar(config, symbols)
        {
            source = scalar_constant(literal, at).into_input(at)?.source;
        }
        sources.push(source);
        recipes.push(recipe);
    }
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
        && let Some(literal) = recipe.clone().scalar(config, symbols)
    {
        return Ok(scalar_constant(literal, span));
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

fn location(config: &Config, span: Span, display: bool) -> String {
    let source = std::fs::read_to_string(config.current_file()).unwrap_or_default();
    let file = if display {
        crate::diagnostic::display_paths(config.current_file()).into_owned()
    } else {
        config.current_file().clone()
    };
    crate::lexer::LineTable::new(&source)
        .span_start(span)
        .map(|p| format!("{file}:{}:{}", p.line, p.column))
        .unwrap_or(file)
}

fn string(value: String, ty: TypeIndex, span: Span) -> ResolvedOperand {
    let mut result = ResolvedOperand::value(
        OperandSource::String {
            value: value.clone(),
            expected: None,
            span,
        },
        ty,
    );
    result.constant = Some(ConstantValue::Immediate(ConstantData::String(value)));
    result.initializer = true;
    result
}
