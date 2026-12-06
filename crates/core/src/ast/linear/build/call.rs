use super::*;
use crate::ast::{FuncIndex, attribute::FuncAttribute, linear::Callee, symbols::PathSymbol};
use crate::parser::out::TempCallee;

pub(super) enum Target {
    Direct(FuncIndex),
    Indirect,
}

pub(super) fn target(
    config: &Config,
    callee: &TempCallee,
    symbols: &dyn Resolution,
    context: Option<&StatementContext>,
) -> Option<Target> {
    let TempCallee::Expr(callee) = callee else {
        return None;
    };
    let path = match &callee.0 {
        TempExpr::Path(path) => path,
        TempExpr::Member { .. } | TempExpr::MacroMember { .. } => return None,
        _ => return Some(Target::Indirect),
    };
    if crate::ast::builtins::numeric_constant(&path.segments).is_some()
        || crate::ast::builtins::lookup(&path.segments.join("::")).is_some()
    {
        return None;
    }
    match symbols.resolve_path(config, path, context)? {
        PathSymbol::Variable(_) => Some(Target::Indirect),
        PathSymbol::Function {
            index,
            generic: false,
        } => {
            let symbol = symbols.get_function_regular(index);
            (symbol.builtin().is_none() && !symbol.constant).then_some(Target::Direct(index))
        }
        _ => None,
    }
}

pub(super) fn resolve_call(
    config: &mut Config,
    target: Target,
    args: Vec<Spanned<TempExpr>>,
    callee: TempCallee,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    let TempCallee::Expr(callee) = callee else {
        unreachable!("resolved expression callee")
    };
    let pipeline = callee.1.start > span.start;
    let (index, pointer) = match target {
        Target::Direct(index) => (index, None),
        Target::Indirect => {
            let callee_span = callee.1;
            let pointer = resolve(config, *callee, symbols, context)?;
            let signature = if pointer.ty.is_empty() {
                None
            } else {
                match symbols.get_type(pointer.ty).unqualified() {
                    crate::ast::types::CompileType::Function(function) => Some(function.signature),
                    _ => None,
                }
            };
            let index = signature
                .ok_or_else(|| illegal(config, IllegalUseError::SymbolNotCallable, span))?;
            (
                index,
                Some(Box::new(pointer.into_input(callee_span)?.source)),
            )
        }
    };
    let symbol = symbols.get_function_regular(index);
    let result_type = symbol.ret_type;
    let params = symbol.params.clone();
    let arguments = args
        .into_iter()
        .map(|arg| {
            let span = arg.1;
            resolve(config, arg, symbols, context).map(|arg| (span, arg))
        })
        .collect::<Result<Vec<_>, _>>()?;

    let variadic = params.last().is_some_and(|(_, name)| name == "...");
    let fixed = params.len() - usize::from(variadic);
    if arguments.len() < fixed || (!variadic && arguments.len() != fixed) {
        return Err(illegal(
            config,
            IllegalUseError::ArgumentCountMismatch,
            span,
        ));
    }
    let symbol = symbols.get_function_regular(index);
    if pointer.is_none()
        && symbol
            .attributes
            .iter()
            .any(|attr| matches!(attr, FuncAttribute::Interrupt(_)))
    {
        return Err(illegal(config, IllegalUseError::InterruptCall, span));
    }
    let parent_is_const = context.is_some_and(|context| {
        matches!(*context.belong(), EnumBool::False(index) if !index.is_empty() && symbols.get_function_regular(index).constant)
    });
    if parent_is_const && (pointer.is_some() || symbol.attributes.contains(&FuncAttribute::Cabi)) {
        return Err(illegal(
            config,
            IllegalUseError::ConstantEvaluation {
                reason: if pointer.is_some() {
                    "const functions cannot make indirect calls"
                } else {
                    "const functions cannot call C functions"
                }
                .into(),
            },
            span,
        ));
    }
    let parameter_spans = arguments
        .iter()
        .zip(&params[..fixed])
        .map(|((span, _), (_, name))| (*span, name.clone()))
        .collect();
    let values = arguments
        .into_iter()
        .enumerate()
        .map(|(i, (arg_span, arg))| {
            let Some((target, _)) = params[..fixed].get(i) else {
                return arg.into_input(arg_span);
            };
            argument(config, arg, *target, arg_span, span, symbols)
        })
        .collect::<Result<Vec<_>, _>>()?;
    if let Some(semantic) = &config.semantic {
        let symbol = symbols.get_function_regular(index);
        semantic
            .borrow_mut()
            .push(crate::ast::semantic::Occurrence {
                symbol: Some(symbol.name.clone()),
                span,
                ty: crate::ast::semantic::function_signature(
                    &symbol.name,
                    false,
                    &symbol.generics,
                    &params,
                    result_type,
                    symbols,
                ),
                kind: "function",
                definition: Some((index.file_id(), symbol.span)),
                parameters: parameter_spans,
            });
    }
    let source = match pointer {
        Some(pointer) => OperandSource::IndirectCall {
            result_type,
            pointer,
            signature: index,
            pipeline,
            values,
            span,
        },
        None => OperandSource::Call {
            result_type,
            callee: Callee::Function(index),
            pipeline,
            values,
            span,
        },
    };
    Ok(ResolvedOperand::value(
        source,
        result_type.unwrap_or(TypeIndex::empty()),
    ))
}

fn argument(
    config: &mut Config,
    value: ResolvedOperand,
    target: TypeIndex,
    arg_span: Span,
    call_span: Span,
    symbols: &dyn Resolution,
) -> Result<OperandInput, EirError> {
    let actual = value.ty;
    let contextual_todo = matches!(value.source, Some(OperandSource::Todo { .. }));
    let same = !actual.is_empty() && target.type_check(false, &actual, symbols);
    let integer = !actual.is_empty() && actual.is_integer(symbols) && target.is_integer(symbols);
    let promotes = integer
        && target.size(symbols) >= actual.size(symbols)
        && matches!(
            value.source,
            Some(OperandSource::Result {
                value: ExprResult::Const { .. },
                ..
            })
        );
    if !same && !promotes && !contextual_todo {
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
            call_span,
        ));
    }
    aggregate::prepare(config, value, target, arg_span, symbols).map(|(input, _)| input)
}
