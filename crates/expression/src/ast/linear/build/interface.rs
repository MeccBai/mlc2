use super::*;
use crate::ast::symbols::SymbolLookup;
use crate::ast::symbols::resolver::{
    associated_candidate, interface_accessible, interface_accessible_from,
};
use crate::ast::{
    arena::InterfaceIndex,
    attribute::FuncAttribute,
    function::InterfaceSymbol,
    linear::CompilerModel,
    types::{TypeContext, resolve_type},
};
use crate::diagnostic::error::ResolveError;
use crate::parser::out::TempType;

use crate::interface::{self as rules, Invalid, LookupError, Origin, Site};
use std::collections::HashMap;

type Candidate = (InterfaceIndex, bool);
struct Lookup<'a> {
    site: crate::ast::config::FileId,
    symbols: &'a mut dyn Resolution,
    context: Option<&'a dyn StatementView>,
}
impl rules::Lookup<TypeIndex, Candidate> for Lookup<'_> {
    fn candidate(&mut self, owner: TypeIndex, name: &str) -> Option<Candidate> {
        associated_candidate(
            owner.with_immutability(false, self.symbols),
            name,
            self.symbols,
        )
    }
    fn pointee(&mut self, ty: TypeIndex) -> Option<TypeIndex> {
        ty.is_ref(self.symbols)
            .then(|| ty.deref(self.symbols).expect("reference base"))
    }
    fn has_receiver(&self, (i, g): Candidate) -> bool {
        self.symbols.get_interface(i, g).has_receiver
    }
    fn visible(&self, (i, g): Candidate, on_self: bool) -> bool {
        interface_accessible_from(self.site, self.symbols, i, g, on_self)
    }
    fn guaranteed(&self, owner: TypeIndex, (i, g): Candidate) -> bool {
        crate::ast::symbols::resolver::guaranteed(self.context, self.symbols, owner, i, g)
    }
}
fn lookup(
    config: &mut Config,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
    owner: TypeIndex,
    name: &str,
    site: Site,
    argument: Option<crate::ast::config::FileId>,
    span: Span,
) -> Result<(Candidate, Option<TypeIndex>), ElirError> {
    let call_site = argument.unwrap_or(config.file_id());
    let previous = (call_site != config.file_id()).then(|| {
        symbols
            .select_file(call_site)
            .expect("macro argument has a registered call-site scope")
    });
    let result = rules::select(
        &mut Lookup {
            site: call_site,
            symbols,
            context,
        },
        owner,
        name,
        site,
    );
    if let Some(prev) = previous {
        symbols.restore_scope(prev);
    }
    result.map_err(|err| match err {
        LookupError::Unknown => {
            let error = match site {
                Site::Member { on_self } => crate::ast::symbols::resolver::missing_method(
                    config, symbols, owner, name, on_self,
                ),
                _ => ResolveError::UnknownInterface,
            };
            config.submit_error(CompileError::Resolve(error), span);
            ElirError { span }
        }
        LookupError::Inaccessible => illegal(config, IllegalUseError::MemberAccessViolation, span),
    })
}

pub(super) fn associated(
    config: &mut Config,
    owner: Spanned<TempType>,
    name: &str,
    args: Vec<crate::Input<'_>>,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<ResolvedOperand, ElirError> {
    let owner = resolve_type(
        config,
        owner,
        symbols,
        context.map(|cx| cx as &dyn TypeContext),
    )
    .ok_or(ElirError { span })?;
    associated_owner(config, owner, name, args, span, symbols, context)
}

pub(super) fn associated_owner(
    config: &mut Config,
    owner: TypeIndex,
    name: &str,
    args: Vec<crate::Input<'_>>,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<ResolvedOperand, ElirError> {
    let owner = owner.with_immutability(false, symbols);
    let ((index, generic), _) = lookup(
        config,
        symbols,
        context,
        owner,
        name,
        Site::Associated,
        None,
        span,
    )?;
    let args = resolve_arguments(config, args, symbols, context, index, generic, Some(owner))?;
    Methods {
        config,
        symbols,
        context,
        span,
    }
    .invoke(
        index,
        generic,
        Origin::Associated(owner),
        vec![],
        args,
        false,
    )
}

struct Methods<'a> {
    config: &'a mut Config,
    symbols: &'a mut dyn Resolution,
    context: Option<&'a dyn StatementView>,
    span: Span,
}
impl Methods<'_> {
    fn invoke(
        &mut self,
        index: InterfaceIndex,
        generic: bool,
        origin: Origin<TypeIndex, ResolvedOperand>,
        constants: Vec<Spanned<TempType>>,
        args: call::Arguments,
        pipeline: bool,
    ) -> Result<ResolvedOperand, ElirError> {
        let span = self.span;
        let (index, (values, effects)) =
            rules::bind::<_, _>(self, index, generic, origin, constants, args, span)?;
        finish(
            self.config,
            index,
            values,
            effects,
            pipeline,
            span,
            self.symbols,
            self.context,
        )
    }
}
impl rules::Host<ResolvedOperand> for Methods<'_> {
    fn symbol(&self, index: InterfaceIndex, generic: bool) -> &InterfaceSymbol {
        self.symbols.get_interface(index, generic)
    }
    fn receiver_kind(&self, symbol: &InterfaceSymbol) -> mlc_syntax::parser::out::ReceiverKind {
        symbol.receiver_kind(self.symbols)
    }
    fn mark_write(&self, base: &ResolvedOperand) {
        base.require_mutable_binding(self.context)
    }
    fn writable(&self, base: &ResolvedOperand) -> bool {
        base.is_writable(self.symbols)
    }
    fn borrow(
        &mut self,
        base: ResolvedOperand,
        op: Operator,
        at: Span,
    ) -> Result<ResolvedOperand, ElirError> {
        let ty = operator_type(&op, base.ty, self.symbols).ty;
        Ok(ResolvedOperand::value(
            OperandSource::Unary {
                op,
                input: Box::new(base.into_input(at)?.source),
                ty,
                span: at,
            },
            ty,
        ))
    }
    fn environment(
        &mut self,
        index: InterfaceIndex,
        generic: bool,
        args: &mut Vec<(Span, ResolvedOperand)>,
    ) -> Result<(), ElirError> {
        let symbol = self.symbols.get_interface(index, generic);
        super::environment::complete(
            self.config,
            args,
            &symbol.params,
            symbol.environment,
            self.span,
            self.symbols,
            self.context
                .map(|cx| cx as &dyn crate::ast::symbols::EnvironmentLookup),
        )
    }
    fn infer(
        &mut self,
        index: InterfaceIndex,
        owner: Option<TypeIndex>,
        args: &[(Span, ResolvedOperand)],
        constants: Vec<Spanned<TempType>>,
    ) -> Result<InterfaceIndex, ElirError> {
        let values = args.iter().map(|(_, value)| value.ty);
        if let Some(owner) = owner {
            let symbol = self.symbols.get_interface(index, true).clone();
            let bindings = crate::infer::associated_bindings(
                self.config,
                &symbol,
                owner,
                values,
                self.span,
                self.symbols,
            )?;
            instantiate(
                self.config,
                index,
                &bindings,
                constants,
                self.span,
                self.symbols,
                self.context,
            )
        } else {
            infer_instance(
                self.config,
                index,
                constants,
                values,
                self.span,
                self.symbols,
                self.context,
            )
        }
    }
    fn invalid(&mut self, cause: Invalid, span: Span) -> ElirError {
        illegal(
            self.config,
            match cause {
                Invalid::OwnedThroughReference => IllegalUseError::OwnedReceiverThroughReference,
                Invalid::Immutable => IllegalUseError::InvalidAssignment,
                Invalid::Constants => IllegalUseError::GenericCountMismatch,
            },
            span,
        )
    }
}
pub(super) fn member(
    config: &mut Config,
    base: crate::Input<'_>,
    name: &str,
    name_span: Span,
    indirect: bool,
    constants: Vec<Spanned<TempType>>,
    args: Vec<crate::Input<'_>>,
    callee_span: Span,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<ResolvedOperand, ElirError> {
    let base_span = base.1;
    let mut base = resolve_access(
        config,
        base,
        if indirect {
            Access::Read
        } else {
            Access::Method(name)
        },
        symbols,
        context,
    )?;
    if crate::ast::dispatch::pointer(base.ty, symbols).is_some() {
        if !indirect || !constants.is_empty() {
            return Err(illegal(
                config,
                IllegalUseError::MemberAccessViolation,
                callee_span,
            ));
        }
        return super::dispatch::member(config, base, name, args, span, symbols, context);
    }
    if indirect && overload::unit(base.ty, symbols) {
        base = overload::deref_ref(
            config,
            base,
            base_span,
            Access::Method(name),
            symbols,
            context,
        )?;
    }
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
        return Err(ElirError { span });
    }
    use crate::ast::types::{CompilerTypes, base_type::DataType};
    match rules::member::<CompilerTypes>(
        symbols,
        owner,
        name,
        indirect,
        !constants.is_empty(),
        args.len(),
    )
    .ok_or_else(|| illegal(config, IllegalUseError::ArgumentCountMismatch, span))?
    {
        rules::Member::EnumValue(ty) => {
            return rules::enum_value(base, ty, base_span, span, config, symbols);
        }
        rules::Member::FirstByte => {
            return rules::first_byte(
                base,
                owner,
                symbols.get_base(DataType::Integer, 8, false),
                indirect,
                base_span,
                span,
                config,
                symbols,
            );
        }
        rules::Member::Field => {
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
            return super::call::value(
                config,
                pointer,
                callee_span,
                constants,
                args,
                callee_span.start > span.start,
                span,
                symbols,
                context,
            );
        }
        rules::Member::Method => {}
    }
    record_receiver(
        config,
        &base,
        base_span,
        indirect,
        is_receiver(&base, context),
        symbols,
    );
    let ((index, generic), _) = lookup(
        config,
        symbols,
        context,
        owner,
        name,
        Site::Member {
            on_self: is_receiver(&base, context),
        },
        None,
        span,
    )?;
    method(
        config,
        base,
        base_span,
        index,
        generic,
        indirect,
        constants,
        args,
        callee_span.start > span.start,
        span,
        symbols,
        context,
    )
}

pub(super) fn auto_call(
    config: &mut Config,
    value: crate::Input<'_>,
    name: &str,
    argument_owner: Option<crate::ast::config::FileId>,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<ResolvedOperand, ElirError> {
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
    let ((index, generic), pointee) = lookup(
        config,
        symbols,
        context,
        original,
        name,
        Site::Auto {
            argument: argument_owner.is_some(),
        },
        argument_owner,
        span,
    )?;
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
        Vec::new(),
        false,
        span,
        symbols,
        context,
    )
}

pub(super) fn method(
    config: &mut Config,
    base: ResolvedOperand,
    base_span: Span,
    index: InterfaceIndex,
    generic: bool,
    indirect: bool,
    constants: Vec<Spanned<TempType>>,
    args: Vec<crate::Input<'_>>,
    pipeline: bool,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<ResolvedOperand, ElirError> {
    let owner = if indirect {
        base.ty.deref(symbols).ok_or(ElirError { span })?
    } else {
        base.ty
    };
    let args = resolve_arguments(config, args, symbols, context, index, generic, Some(owner))?;
    method_values(
        config, base, base_span, index, generic, indirect, constants, args, pipeline, span,
        symbols, context,
    )
}

pub(super) fn method_values(
    config: &mut Config,
    base: ResolvedOperand,
    base_span: Span,
    index: InterfaceIndex,
    generic: bool,
    indirect: bool,
    constants: Vec<Spanned<TempType>>,
    args: call::Arguments,
    pipeline: bool,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<ResolvedOperand, ElirError> {
    Methods {
        config,
        symbols,
        context,
        span,
    }
    .invoke(
        index,
        generic,
        Origin::Member {
            base,
            at: base_span,
            indirect,
        },
        constants,
        args,
        pipeline,
    )
}
pub(super) fn path_call(
    config: &mut Config,
    index: InterfaceIndex,
    generic: bool,
    explicit: Option<Vec<Spanned<TempType>>>,
    args: Vec<crate::Input<'_>>,
    pipeline: bool,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<ResolvedOperand, ElirError> {
    if !interface_accessible(config, symbols, index, generic, false) {
        return Err(illegal(
            config,
            IllegalUseError::MemberAccessViolation,
            span,
        ));
    }
    let (index, generic) = if let Some(explicit) = explicit {
        let symbol = symbols.get_interface(index, true).clone();
        let (bindings, constants) = crate::ast::types::pack::explicit(
            config,
            explicit,
            &symbol.generics,
            &symbol.generic_map,
            symbol.const_generics.len(),
            span,
            symbols,
            context.map(|cx| cx as &dyn TypeContext),
        )
        .ok_or(ElirError { span })?;
        let index = instantiate(config, index, &bindings, constants, span, symbols, context)?;

        (index, false)
    } else {
        (index, generic)
    };
    let args = resolve_arguments(config, args, symbols, context, index, generic, None)?;
    Methods {
        config,
        symbols,
        context,
        span,
    }
    .invoke(index, generic, Origin::Path, vec![], args, pipeline)
}
pub fn infer_instance(
    config: &mut Config,
    index: InterfaceIndex,
    constants: Vec<Spanned<TempType>>,
    values: impl ExactSizeIterator<Item = TypeIndex>,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<InterfaceIndex, ElirError> {
    let symbol = symbols.get_interface(index, true).clone();
    let bindings = crate::infer::call_bindings(
        config,
        &symbol.params,
        symbol.has_receiver,
        &symbol.generics,
        &symbol.generic_map,
        HashMap::new(),
        Default::default(),
        values,
        span,
        symbols,
    )?;
    instantiate(config, index, &bindings, constants, span, symbols, context)
}

fn instantiate(
    config: &mut Config,
    index: InterfaceIndex,
    bindings: &HashMap<crate::ast::GenericIndex, TypeIndex>,
    constants: Vec<Spanned<TempType>>,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<InterfaceIndex, ElirError> {
    let constants = if constants.is_empty() {
        Default::default()
    } else {
        let template = symbols.get_interface(index, true).clone();
        call::resolve_constants(
            config,
            index.file_id(),
            template.exported,
            &template.generic_map,
            bindings,
            &template.const_generics,
            constants,
            span,
            symbols,
            context,
        )?
    };
    let index = symbols.instantiate_interface(
        index,
        config,
        bindings,
        constants,
        context.and_then(|cx| cx.instantiation_actives()),
        span,
    );
    if config.is_poisoned() || index.is_empty() {
        Err(ElirError { span })
    } else {
        Ok(index)
    }
}

fn resolve_arguments(
    config: &mut Config,
    args: Vec<crate::Input<'_>>,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
    index: InterfaceIndex,
    generic: bool,
    owner: Option<TypeIndex>,
) -> Result<call::Arguments, ElirError> {
    let symbol = symbols.get_interface(index, generic);
    let mut params = rules::parameters(symbol, owner.is_some());
    if generic
        && !args.is_empty()
        && let Some(owner) = owner
    {
        let names = symbol.generic_map.clone();
        let bindings = crate::infer::result_bindings(symbol.owner, owner, &names, symbols);
        if !bindings.is_empty() && bindings.len() == names.len() {
            call::specialize_params(config, &mut params, &args, &bindings, symbols, context)?;
        }
    }
    call::arguments(config, args, &params, symbols, context)
}

fn finish(
    config: &mut Config,
    index: InterfaceIndex,
    args: Vec<(Span, ResolvedOperand)>,
    effects: call::EmptySpreads,
    pipeline: bool,
    span: Span,
    symbols: &dyn SymbolLookup,
    context: Option<&dyn StatementView>,
) -> Result<ResolvedOperand, ElirError> {
    let symbol = symbols.get_interface_regular(index);
    if symbol
        .attributes
        .iter()
        .any(|attribute| matches!(attribute, FuncAttribute::Interrupt(_)))
    {
        return Err(illegal(config, IllegalUseError::InterruptCall, span));
    }
    let Some(_) = crate::call::fixed_params(&symbol.params, args.len()) else {
        return Err(illegal(
            config,
            IllegalUseError::ArgumentCountMismatch,
            span,
        ));
    };
    call::check_async_transfer(config, symbol.ret_type, &args, symbols, span)?;

    let (source, parameters) = rules::lower::<CompilerModel, _>(
        index,
        symbol.has_receiver,
        &symbol.params,
        symbol.ret_type,
        args,
        effects,
        pipeline,
        span,
        |value, target, at| match target {
            Some(ty) => {
                value.passed_to(ty, symbols, context);
                call::argument(config, value, ty, at, span, symbols)
            }
            None => value.into_input(at),
        },
    )?;
    let result_type = symbol.ret_type;
    if let Some(semantic) = config.semantic_index() {
        semantic.push(crate::ast::semantic::Occurrence {
            symbol: Some(symbol.name.clone()),
            span,
            ty: crate::ast::semantic::interface_signature(symbol, symbols),
            kind: "method",
            definition: Some((index.file_id(), symbol.span)),
            parameters,
        });
    }
    Ok(ResolvedOperand::value(
        source,
        result_type.unwrap_or_else(TypeIndex::empty),
    ))
}
