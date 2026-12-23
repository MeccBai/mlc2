use super::*;
use crate::ast::symbols::SymbolLookup;
use crate::ast::types::CompileType;
use crate::ast::{FuncIndex, attribute::FuncAttribute, symbols::PathSymbol};
use crate::parser::out::TempCallee;

use mlc_expression::call as calls;
type Target = calls::Target<FuncIndex>;
type Model = crate::ast::linear::CompilerModel;
pub(super) type EmptySpreads = calls::EmptySpreads<OperandInput>;
pub(super) type Arguments = calls::Arguments<ResolvedOperand, OperandInput>;
pub(super) type IndirectTarget = calls::IndirectTarget<Model>;

pub(super) fn specialize_params(
    config: &mut Config,
    params: &mut [TypeIndex],
    args: &[Spanned<TempExpr>],
    bindings: &crate::infer::Bindings,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<(), EirError> {
    calls::specialize_params(params, args, |ty, span| {
        if ty.is_empty() || !ty.is_generic(symbols) {
            return Ok(ty);
        }
        ty.instantiation(
            config,
            bindings,
            symbols,
            context.and_then(|ctx| ctx.instantiation_actives()),
            span,
        )
        .ok_or(EirError { span })
    })
}

struct ArgumentHost<'a> {
    config: &'a mut Config,
    symbols: &'a mut dyn Resolution,
    context: Option<&'a dyn StatementView>,
}

impl calls::ArgumentHost<TypeIndex, ResolvedOperand, OperandInput> for ArgumentHost<'_> {
    fn pack_len(&self, name: &str) -> Option<usize> {
        let cx = self.context?;
        if cx.lookup(name).is_some() {
            return None;
        }
        let id = cx.type_bindings().get(&format!("$args:{name}"))?;
        let CompileType::TypePack(pack) = self.symbols.get_type(*id) else {
            return None;
        };
        Some(pack.len())
    }

    fn resolve(
        &mut self,
        arg: Spanned<TempExpr>,
        expected: Option<TypeIndex>,
    ) -> Result<ResolvedOperand, EirError> {
        match expected {
            Some(ty) if crate::ast::types::pack::parameter(ty, self.symbols).is_none() => {
                resolve_as(self.config, arg, ty, self.symbols, self.context)
            }
            _ => resolve(self.config, arg, self.symbols, self.context),
        }
    }

    fn spread(
        &mut self,
        value: ResolvedOperand,
        span: Span,
        out: &mut Arguments,
    ) -> Result<(), EirError> {
        spread(
            self.config,
            value,
            span,
            self.symbols,
            self.context,
            &mut out.0,
            &mut out.1,
        )
    }

    fn invalid_count(&mut self, span: Span) -> EirError {
        illegal(self.config, IllegalUseError::ArgumentCountMismatch, span)
    }
}

pub(super) fn arguments(
    config: &mut Config,
    args: impl IntoIterator<Item = Spanned<TempExpr>>,
    params: &[TypeIndex],
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<Arguments, EirError> {
    calls::arguments(
        &mut ArgumentHost {
            config,
            symbols,
            context,
        },
        args,
        params,
    )
}

fn spread(
    config: &mut Config,
    mut value: ResolvedOperand,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
    values: &mut Vec<(Span, ResolvedOperand)>,
    effects: &mut EmptySpreads,
) -> Result<(), EirError> {
    use crate::ast::statement::{BranchRecipe, Statement};
    let count =
        match (!value.ty.is_empty()).then(|| symbols.get_type(value.ty).unqualified(symbols)) {
            Some(CompileType::Unit(unit)) if unit.is_tuple() => unit.members.len(),
            _ => {
                return Err(illegal(
                    config,
                    IllegalUseError::InvalidBuiltinArgument {
                        name: "std::meta::Args".into(),
                    },
                    span,
                ));
            }
        };
    if count == 0 {
        let mut input = value.into_input(span)?;
        input.transfer = Some(super::super::Transfer::Discard);
        effects.push(values.len(), input);
        return Ok(());
    }
    // A place can be projected directly. Bind other receivers exactly once
    // before projecting them, preserving normal field moves and loans.
    let mut first = None;
    if count > 1 && !matches!(value.source, Some(OperandSource::Result { .. })) {
        let ty = value.ty;
        let binding = control::new_binding(config, ty, span);
        let (input, recipe) = prepare_binding(config, value, ty, span, symbols)?;
        first = Some(OperandSource::Control {
            binding: binding.as_ref().into(),
            body: Box::new(Statement::Initialize(
                binding.clone(),
                input,
                BranchRecipe(recipe),
            )),
            span,
        });
        value = ResolvedOperand::value(
            OperandSource::Result {
                value: ExprResult::Variable {
                    id: binding.as_ref().into(),
                    span,
                },
                span,
            },
            ty,
        );
    }
    for i in 0..count {
        let mut base = value.clone();
        if let Some(source) = first.take() {
            base.source = Some(source);
        }
        let field = project_member(
            config,
            base,
            span,
            &format!("_{i}"),
            span,
            false,
            span,
            symbols,
            context,
        )?;
        values.push((span, field));
    }
    Ok(())
}

pub(super) fn resolve_call(
    config: &mut Config,
    target: Target,
    args: Vec<Spanned<TempExpr>>,
    callee: TempCallee,
    expected: Option<TypeIndex>,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<ResolvedOperand, EirError> {
    let calls::Plan {
        target,
        types,
        pipeline,
    } = calls::plan(target, callee, span, |index| {
        let params = &symbols.get_function(index, true).generics;
        (
            params.len(),
            params.last().is_some_and(|n| n.starts_with("$args:")),
        )
    })
    .ok_or_else(|| illegal(config, IllegalUseError::GenericCountMismatch, span))?;
    let (index, prefix) = match target {
        Target::Explicit(index) => (
            instantiate_explicit(config, index, types, span, symbols, context)?,
            Vec::new(),
        ),
        Target::Direct(index) | Target::Inferred(index) => (index, types),
    };
    let inferred = matches!(target, Target::Inferred(_));
    let symbol = symbols.get_function(index, inferred);
    let mut params = symbol.params.iter().map(|p| p.0).collect::<Vec<_>>();
    let mut hints = Default::default();
    if inferred
        && let Some(expected) = expected
        && let Some(ret) = symbol.ret_type
    {
        let names = symbol.generic_map.clone();
        hints = crate::infer::result_bindings(ret, expected, &names, symbols);
        let template = symbols.get_function(index, true);
        for name in template.generics.iter().take(prefix.len()) {
            hints.remove(&names[name]);
        }
        if hints.len() == names.len() && !hints.is_empty() {
            specialize_params(config, &mut params, &args, &hints, symbols, context)?;
        }
    }
    let (mut arguments, effects) = arguments(config, args, &params, symbols, context)?;
    let symbol = symbols.get_function(index, matches!(target, Target::Inferred(_)));
    if symbol.const_signature.is_none() {
        super::environment::complete(
            config,
            &mut arguments,
            &symbol.params,
            symbol.environment,
            false,
            span,
            symbols,
            context.map(|cx| cx as &dyn crate::ast::symbols::EnvironmentLookup),
        )?;
    }
    let index = if matches!(target, Target::Inferred(_)) {
        instantiate_inferred(
            config, index, prefix, hints, &arguments, span, symbols, context,
        )?
    } else {
        index
    };
    finish(
        config,
        index,
        None,
        (arguments, effects),
        pipeline,
        span,
        symbols,
        context,
    )
}

pub(super) fn indirect(
    config: &mut Config,
    args: Vec<Spanned<TempExpr>>,
    pipeline: bool,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<ResolvedOperand, EirError> {
    let mut args = args.into_iter();
    let first = args
        .next()
        .ok_or_else(|| illegal(config, IllegalUseError::ArgumentCountMismatch, span))?;
    let pointer_span = first.1;
    let pointer = resolve(config, first, symbols, context)?;
    pointer_call(
        config,
        pointer,
        pointer_span,
        args,
        pipeline,
        span,
        symbols,
        context,
    )
}

pub(super) fn value(
    config: &mut Config,
    callee: ResolvedOperand,
    callee_span: Span,
    explicit: Vec<Spanned<crate::parser::out::TempType>>,
    args: Vec<Spanned<TempExpr>>,
    pipeline: bool,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<ResolvedOperand, EirError> {
    if let Some((index, generic)) = overload::call_target(callee.ty, symbols) {
        if !crate::ast::symbols::resolver::interface_accessible(
            config, symbols, index, generic, false,
        ) && !crate::ast::symbols::resolver::guaranteed(
            context, symbols, callee.ty, index, generic,
        ) {
            return Err(illegal(
                config,
                IllegalUseError::MemberAccessViolation,
                span,
            ));
        }
        return interface::method(
            config,
            callee,
            callee_span,
            index,
            generic,
            false,
            explicit,
            args,
            pipeline,
            span,
            symbols,
            context,
        );
    }
    if !explicit.is_empty()
        && !callee.ty.is_empty()
        && matches!(
            symbols.get_type(callee.ty).unqualified(symbols),
            CompileType::Function(_)
        )
    {
        return Err(illegal(config, IllegalUseError::GenericCountMismatch, span));
    }
    pointer_call(
        config,
        callee,
        callee_span,
        args,
        pipeline,
        span,
        symbols,
        context,
    )
}
fn pointer_call(
    config: &mut Config,
    pointer: ResolvedOperand,
    pointer_span: Span,
    args: impl IntoIterator<Item = Spanned<TempExpr>>,
    pipeline: bool,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<ResolvedOperand, EirError> {
    let index = if !pointer.ty.is_empty()
        && let crate::ast::types::CompileType::Function(function) =
            symbols.get_type(pointer.ty).unqualified(symbols)
    {
        function.signature
    } else {
        return Err(illegal(
            config,
            IllegalUseError::SymbolNotCallable,
            pointer_span,
        ));
    };
    let pointer = Box::new(pointer.into_input(pointer_span)?.source);
    let params = symbols
        .get_function_regular(index)
        .params
        .iter()
        .map(|p| p.0)
        .collect::<Vec<_>>();
    let args = arguments(config, args, &params, symbols, context)?;
    finish(
        config,
        index,
        Some(IndirectTarget::Pointer(pointer)),
        args,
        pipeline,
        span,
        symbols,
        context,
    )
}

pub(super) fn check_async_transfer(
    config: &mut Config,
    result: Option<TypeIndex>,
    args: &[(Span, ResolvedOperand)],
    symbols: &dyn SymbolLookup,
    span: Span,
) -> Result<(), EirError> {
    let Some(result) = result.filter(|ty| ty.is_async(symbols)) else {
        return Ok(());
    };
    check_send(
        config,
        symbols,
        std::iter::once((result, span))
            .chain(args.iter().map(|(at, arg)| (arg.ty, *at)))
            .collect(),
    )
}

pub(in crate::ast) fn check_send(
    config: &mut Config,
    symbols: &dyn SymbolLookup,
    mut pending: Vec<(TypeIndex, Span)>,
) -> Result<(), EirError> {
    while let Some((ty, span)) = pending.pop() {
        if let Some(name) = ty.non_send_resource(symbols) {
            return Err(illegal(
                config,
                IllegalUseError::ThreadLocalValue { name },
                span,
            ));
        }
    }
    Ok(())
}

pub(super) fn finish(
    config: &mut Config,
    index: FuncIndex,
    pointer: Option<IndirectTarget>,
    (arguments, effects): Arguments,
    pipeline: bool,
    span: Span,
    symbols: &dyn SymbolLookup,
    context: Option<&dyn StatementView>,
) -> Result<ResolvedOperand, EirError> {
    let symbol = symbols.get_function_regular(index);
    let result_type = symbol.ret_type;
    let params = symbol.params.clone();
    let Some(fixed) = calls::fixed_params(&params, false, arguments.len()) else {
        return Err(illegal(
            config,
            IllegalUseError::ArgumentCountMismatch,
            span,
        ));
    };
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
    if parent_is_const
        && (pointer.is_some() || symbol.attributes.iter().any(FuncAttribute::uses_c_abi))
    {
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
    if symbol.attributes.contains(&FuncAttribute::Ffi) {
        require_unsafe(config, symbols, context, &symbol.name, span)?;
    }
    let constant = pointer.is_none() && symbol.constant;
    let generated_diagnostic = context.is_some_and(|c| c.diagnostic_call() == Some(span))
        // Captured types can contain qualified names inside the instance arguments.
        && symbol
            .name
            .split('<')
            .next()
            .unwrap()
            .rsplit("::")
            .next()
            .is_some_and(|n| n.starts_with("__mlc_macro_diagnostic_"));
    if constant && !generated_diagnostic && (parent_is_const || index.file_id() == config.file_id())
    {
        let reason = if parent_is_const {
            "const functions cannot call other const functions or themselves"
        } else {
            "const functions cannot be called from their defining module"
        };
        return Err(illegal(
            config,
            IllegalUseError::ConstantEvaluation {
                reason: reason.into(),
            },
            span,
        ));
    }
    check_async_transfer(config, result_type, &arguments, symbols, span)?;
    let parameter_spans = arguments
        .iter()
        .zip(&params[..fixed])
        .map(|((span, _), (_, name))| (*span, name.clone()))
        .collect();
    let (values, constants): (Vec<_>, Vec<_>) = arguments
        .into_iter()
        .enumerate()
        .map(|(i, (at, arg))| {
            let (input, recipe) = match params[..fixed].get(i) {
                Some((target, _)) => {
                    let macro_read = i
                        .checked_sub(params.len() - symbol.macro_reads.len())
                        .and_then(|slot| symbol.macro_reads.get(slot))
                        .and_then(|slot| slot.get())
                        == Some(&true);
                    if macro_read {
                        arg.shared_read(context);
                    } else {
                        arg.passed_to(*target, symbols, context);
                    }
                    argument_with_constant(config, arg, *target, at, span, symbols)?
                }
                None => {
                    let recipe = arg.constant.clone();
                    (arg.into_input(at)?, recipe)
                }
            };
            Ok((input, recipe.map(|recipe| (at, recipe))))
        })
        .collect::<Result<Vec<_>, EirError>>()?
        .into_iter()
        .unzip();
    if let Some(semantic) = config.semantic_index() {
        let symbol = symbols.get_function_regular(index);
        semantic.push(crate::ast::semantic::Occurrence {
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
    let has_effects = !effects.is_empty();
    let source = calls::source(index, pointer, values, effects, pipeline, result_type, span);
    let mut value = ResolvedOperand::value(source, result_type.unwrap_or_else(TypeIndex::empty));
    if constant && !has_effects {
        value.constant = constants
            .into_iter()
            .collect::<Option<_>>()
            .map(|arguments| ConstantValue::Call {
                function: index,
                arguments,
                span,
            });
    }
    Ok(value)
}

impl crate::constant_eval::CtfeInstance {
    /// Resolve the template in the host arena. No target arena index crosses the boundary.
    pub fn instantiate(
        &self,
        config: &mut Config,
        package: &mut crate::ast::symbols::PackageSymbolTable,
    ) -> Result<FuncIndex, String> {
        let mut symbols = package.resolve_context(config.file_id());
        let path = crate::parser::out::TempPath {
            segments: self.name.split("::").map(str::to_owned).collect(),
        };
        let Some(PathSymbol::Function {
            index,
            generic: true,
        }) = symbols.resolve_path(config, &path, None)
        else {
            return Err(format!("Missing host CTFE template `{}`", self.name));
        };
        let symbol = symbols.get_function(index, true);
        if !symbol.constant || index.file_id() != config.file_id() {
            return Err(format!("Invalid host CTFE template `{}`", self.name));
        }
        let span = symbol.span;
        instantiate_explicit(
            config,
            index,
            self.arguments.clone(),
            span,
            &mut symbols,
            None,
        )
        .map_err(|_| {
            config
                .error_handle()
                .first_error()
                .map(|e| e.to_string())
                .unwrap_or_else(|| format!("Could not instantiate host template `{}`", self.name))
        })
    }
}

pub(super) fn instantiate_explicit(
    config: &mut Config,
    index: FuncIndex,
    arguments: Vec<Spanned<crate::parser::out::TempType>>,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<FuncIndex, EirError> {
    let mut arguments = arguments;
    let name = &symbols.get_function(index, true).name;
    let index = if let Some(implementation) = crate::ast::specialization::select(
        config,
        symbols,
        index.file_id(),
        name,
        &mut arguments,
        span,
    )
    .map_err(|_| EirError { span })?
    {
        let file = symbols.symbols_in(implementation.file);
        if arguments.is_empty()
            && let Some(target) = file.function_by_name(&implementation.name)
        {
            return Ok(target);
        }
        file.generic_function_by_name(&implementation.name)
            .ok_or_else(|| illegal(config, IllegalUseError::GenericCountMismatch, span))?
    } else {
        index
    };
    let symbol = symbols.get_function(index, true).clone();
    let (bindings, constants) = crate::ast::types::pack::explicit(
        config,
        arguments,
        &symbol.generics,
        &symbol.generic_map,
        symbol.const_generics.len(),
        span,
        symbols,
        context.map(|cx| cx as &dyn crate::ast::types::TypeContext),
    )
    .ok_or(EirError { span })?;
    let constants = resolve_constants(
        config,
        index.file_id(),
        symbol.exported,
        &symbol.generic_map,
        &bindings,
        &symbol.const_generics,
        constants,
        span,
        symbols,
        context,
    )?;
    let instance = symbols.instantiate_function(
        index,
        config,
        &bindings,
        constants,
        context.and_then(|ctx| ctx.instantiation_actives()),
        span,
    );
    if config.is_poisoned() {
        Err(EirError { span })
    } else {
        Ok(instance)
    }
}

fn instantiate_inferred(
    config: &mut Config,
    index: FuncIndex,
    prefix: Vec<Spanned<crate::parser::out::TempType>>,
    hints: crate::infer::Bindings,
    arguments: &[(Span, ResolvedOperand)],
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<FuncIndex, EirError> {
    let symbol = symbols.get_function(index, true).clone();
    if !symbol.const_generics.is_empty() {
        return Err(illegal(config, IllegalUseError::GenericCountMismatch, span));
    }
    let mut bindings = std::collections::HashMap::new();
    for (name, arg) in symbol.generics.iter().zip(prefix) {
        let span = arg.1;
        let ty = crate::ast::types::resolve_type(
            config,
            arg,
            symbols,
            context.map(|ctx| ctx as &dyn crate::ast::types::TypeContext),
        )
        .ok_or(EirError { span })?;
        bindings.insert(symbol.generic_map[name], ty);
    }
    let bindings = crate::infer::call_bindings(
        config,
        &symbol.params,
        None,
        &symbol.generics,
        &symbol.generic_map,
        bindings,
        hints,
        arguments.iter().map(|(_, arg)| arg.ty),
        span,
        symbols,
    )?;
    let instance = index.instantiation(
        config,
        &bindings,
        symbols,
        context.and_then(|ctx| ctx.instantiation_actives()),
        span,
    );
    if config.is_poisoned() {
        Err(EirError { span })
    } else {
        Ok(instance)
    }
}

pub(super) fn argument(
    config: &mut Config,
    value: ResolvedOperand,
    target: TypeIndex,
    arg_span: Span,
    call_span: Span,
    symbols: &dyn SymbolLookup,
) -> Result<OperandInput, EirError> {
    argument_with_constant(config, value, target, arg_span, call_span, symbols)
        .map(|(input, _)| input)
}

fn argument_with_constant(
    config: &mut Config,
    value: ResolvedOperand,
    target: TypeIndex,
    arg_span: Span,
    call_span: Span,
    symbols: &dyn SymbolLookup,
) -> Result<(OperandInput, Option<ConstantValue>), EirError> {
    let actual = value.ty;
    let contextual_todo = matches!(value.source, Some(OperandSource::Todo { .. }));
    let literal = matches!(
        value.source,
        Some(OperandSource::Result {
            value: ExprResult::Const { .. },
            ..
        })
    );
    if !contextual_todo
        && !(literal && actual.is_empty())
        && !matches!(symbols.get_type(target).unqualified(symbols), CompileType::Unit(u) if u.variant.is_some())
        && !crate::infer::numeric::accepts_argument(actual, target, literal, symbols)
    {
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
    aggregate::prepare(config, value, target, arg_span, symbols)
}

pub(super) fn unresolved(
    config: &mut Config,
    path: Option<&crate::parser::out::TempPath>,
    symbols: &dyn SymbolLookup,
    context: Option<&dyn StatementView>,
    span: Span,
) -> EirError {
    use crate::diagnostic::error::ResolveError;
    let error = match path.and_then(|path| symbols.resolve_path(config, path, context)) {
        Some(PathSymbol::Interface { .. } | PathSymbol::Function { .. }) => {
            CompileError::IllegalUse(IllegalUseError::UnsupportedGenericCall)
        }
        Some(PathSymbol::GenericParameter(_)) => {
            CompileError::IllegalUse(IllegalUseError::TypeUsedAsValue)
        }
        Some(PathSymbol::Variable(binding)) if binding.is_poisoned() => {
            config.propagate_poison();
            return EirError { span };
        }
        Some(PathSymbol::EnumValue(_) | PathSymbol::Variable(_)) => {
            CompileError::IllegalUse(IllegalUseError::SymbolNotCallable)
        }
        None => CompileError::Resolve(ResolveError::UnknownFunction),
    };
    config.submit_error(error, span);
    EirError { span }
}

pub(super) fn resolve_constants(
    config: &mut Config,
    file: crate::ast::config::FileId,
    exported: bool,
    generic_map: &std::collections::HashMap<String, crate::ast::GenericIndex>,
    bindings: &std::collections::HashMap<crate::ast::GenericIndex, TypeIndex>,
    declared: &[crate::ast::const_generic::ConstParam],
    constants: Vec<Spanned<TempType>>,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<crate::ast::const_generic::ConstArguments, EirError> {
    if declared.len() != constants.len() {
        return Err(illegal(config, IllegalUseError::GenericCountMismatch, span));
    }
    if constants.is_empty() {
        return Ok(Default::default());
    }
    let types = generic_map
        .iter()
        .map(|(name, id)| (name.clone(), bindings[id]))
        .collect::<std::collections::HashMap<_, _>>();
    let expected = crate::ast::symbols::owner::in_owner(
        config,
        symbols,
        file,
        exported,
        span,
        |config, symbols| {
            declared
                .iter()
                .map(|param| {
                    crate::ast::types::resolve_type(config, param.ty.clone(), symbols, Some(&types))
                })
                .collect::<Option<Vec<_>>>()
        },
    )
    .flatten()
    .ok_or(EirError { span })?;
    super::const_arguments(config, declared, expected, constants, symbols, context)
        .ok_or(EirError { span })
}
pub(super) fn require_unsafe(
    config: &mut Config,
    symbols: &dyn SymbolLookup,
    context: Option<&dyn StatementView>,
    operation: &str,
    span: Span,
) -> Result<(), EirError> {
    let allowed = match context.map(|c| c.belong()) {
        Some(EnumBool::False(index)) if !index.is_empty() => symbols
            .get_function_regular(*index)
            .attributes
            .contains(&FuncAttribute::Unsafe),
        Some(EnumBool::True(index)) => symbols
            .get_interface_regular(*index)
            .attributes
            .contains(&FuncAttribute::Unsafe),
        _ => false,
    };
    if allowed {
        Ok(())
    } else {
        Err(illegal(
            config,
            IllegalUseError::UnsafeRequired {
                operation: operation.into(),
            },
            span,
        ))
    }
}
