use crate::ast::statement::StatementBuilder;
use crate::ast::symbols::Resolution;
use crate::ast::symbols::SymbolLookup;

// Test-only statements and production ELIR must both remain shareable.
const _: () = {
    const fn shared<T: Send + Sync>() {}
    shared::<super::linear::LinearBody>();
    shared::<super::Function>();
};
use crate::visibility::TempVisibilityExt;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use crate::ast::arena::{FuncIndex, InterfaceIndex, get_ident};
use crate::ast::attribute::{self, Attribute, FuncAttribute, validate};
use crate::ast::symbol_name::SymbolName;
use crate::ast::types::{self, resolve_type};
use crate::ast::{Config, GenericIndex, TypeIndex, builtins};
use crate::ast::{
    statement::Statement,
    symbols::{EnumBool, SymbolTable},
};
use crate::diagnostic::error::{CompileError, ResolveError};
use crate::lexer::Span;
use crate::parser::Scope;
use crate::parser::out::{TempFuncSymbol, TempInterfaceSymbol, TempType, TempVisibility};

mod constant;
pub(crate) mod instantiate;
pub use instantiate::InstantiationActives;
pub use mlc_context::ast::function::{
    FuncBody, FuncSymbol, Interface, InterfaceSymbol, TemplateBody, bindings,
};

use super::linear::VariableId;

pub(crate) fn bind_function(
    config: &mut Config,
    mut prototype: TempFuncSymbol,
    symbols: &mut dyn Resolution,
) -> (FuncSymbol, Span) {
    let name_span = prototype.name_span;
    if prototype.constant && prototype.visibility != TempVisibility::Export {
        config.submit_error(
            CompileError::IllegalUse(
                crate::diagnostic::error::IllegalUseError::ConstantEvaluation {
                    reason: "const functions must be exported".into(),
                },
            ),
            name_span,
        );
    }
    let mut attributes = FuncAttribute::parse(config, prototype.attributes, name_span);
    if attributes.contains(&FuncAttribute::Unlock) {
        config.submit_error(
            CompileError::IllegalUse(crate::diagnostic::error::IllegalUseError::InvalidUnlock),
            name_span,
        );
    }
    if attributes
        .iter()
        .any(|attribute| matches!(attribute, FuncAttribute::Operator(_)))
    {
        attribute::invalid_operator(
            config,
            name_span,
            "operator attributes require an interface with a Unit receiver",
        );
    }
    if prototype.visibility == TempVisibility::Export
        && attributes
            .iter()
            .any(|attribute| matches!(attribute, FuncAttribute::Interrupt(_)))
    {
        config.submit_error(
            CompileError::IllegalUse(crate::diagnostic::error::IllegalUseError::InterruptExport),
            name_span,
        );
    }
    if let Some(kind) = config
        .builtin_module()
        .and_then(|module| builtins::module_builtin(module.name(), &prototype.name))
    {
        attributes.insert(FuncAttribute::Builtin(kind));
    }
    validate::callable(
        config,
        &attributes,
        !prototype.generics.is_empty(),
        name_span,
    );
    let macro_reads = prototype
        .generics
        .iter()
        .filter(|parameter| !prototype.constant && parameter.argument_owner.is_some())
        .map(|_| std::sync::OnceLock::new())
        .collect();
    let name = SymbolName::callable(None, &prototype.name);
    bindings::args_parameter(config, &prototype.params, &mut prototype.generics, symbols);
    let (type_params, const_generics) =
        super::const_generic::split(config, prototype.generics, symbols);
    let (generics, generic_map, types) =
        bindings::generics(config, "func", &name, type_params, symbols);
    let environment = prototype
        .params
        .iter()
        .filter(|param| param.environment)
        .count();
    let contract = super::contract::Contract::signature(
        &prototype.writes,
        &prototype.params,
        prototype.return_type.as_ref().map(|r| &r.0),
        None,
    );
    let parameter_bindings = prototype
        .params
        .iter()
        .map(|param| (param.name_span, param.binding))
        .collect();
    let mut const_signature = None;
    let (params, ret_type) = if const_generics.is_empty() {
        bindings::signature(
            config,
            prototype.params,
            prototype.return_type,
            &types,
            symbols,
        )
    } else {
        const_signature = Some((prototype.params, prototype.return_type));
        (vec![], None)
    };

    validate::parameters(config, &attributes, &params, symbols, name_span);
    super::linear::build::environment::validate(config, &params, environment, symbols, name_span);
    (
        FuncSymbol {
            const_generics,
            macro_reads,
            const_instance: None,
            const_signature,
            span: name_span,
            name,
            params,
            contract,
            parameter_bindings,
            environment,
            ret_type,
            generics,
            generic_map,
            attributes,
            constant: prototype.constant,
            exported: prototype.visibility.normal_export(config, &name_span),
        },
        name_span,
    )
}

pub(crate) fn build_function(
    config: &mut Config,
    index: FuncIndex,
    prototype: Option<Scope>,
    symbols: &mut dyn Resolution,
) -> FuncBody {
    let symbol = symbols.get_function_regular(index).clone();
    let parameters =
        bindings::source_parameters(&symbol.params, &symbol.parameter_bindings, symbols);
    let (body, tail) = if let Some(prototype) = prototype {
        let mut context = bindings::context(
            config,
            EnumBool::False(index),
            &parameters,
            &symbol.generic_map,
            &HashMap::new(),
            symbol.span,
        );
        context.register_environment_parameters(&parameters, symbol.environment);
        let parsed =
            StatementBuilder::parse_scope_with_tail(config, prototype, symbols, &mut context);
        bindings::warn_mut_parameters(config, &context, &parameters, symbols);
        parsed
    } else {
        (Vec::new(), None)
    };

    StatementBuilder::warn_unused(&body, config);
    checked_function(index, body, tail, parameters, symbols, config)
}

fn checked_function(
    index: FuncIndex,
    body: Vec<Statement>,
    tail: Option<Span>,
    parameters: Vec<VariableId>,
    symbols: &dyn SymbolLookup,
    config: &mut Config,
) -> FuncBody {
    let symbol = symbols.get_function_regular(index);
    let span = symbol.span;
    #[cfg(test)]
    let syntax_body = body.clone();
    let expansion = mlc_syntax::language::is_macro_body(&symbol.name)
        .then(|| Arc::from(body.clone()));
    let elir = plan_checked_body(
        config,
        symbols,
        body,
        parameters,
        &symbol.contract,
        symbol.ret_type,
        tail.unwrap_or(span),
    )
    .and_then(|elir| {
        constant::check_constants(index, &elir, symbols, config);
        if config.is_poisoned() {
            return Err(super::linear::ElirError { span });
        }
        Ok(elir)
    });
    let mut result = FuncBody::new(span, index, elir);
    result.expansion = expansion;
    #[cfg(test)]
    let result = result.with_test_body(syntax_body);
    result
}

fn receiver_type(
    kind: crate::parser::out::ReceiverKind,
    owner: TypeIndex,
    symbols: &mut dyn Resolution,
) -> Option<TypeIndex> {
    if owner.is_empty() || !kind.present() {
        return None;
    }
    Some(if kind.owned() {
        owner.with_immutability(!kind.mutable(), symbols)
    } else {
        owner.make_ref(symbols, kind.mutable())
    })
}

pub(crate) fn bind_interface(
    config: &mut Config,
    mut prototype: TempInterfaceSymbol,
    symbols: &mut dyn Resolution,
) -> (InterfaceSymbol, Span) {
    let name_span = prototype.name_span;
    let mut attributes = FuncAttribute::parse(config, prototype.attributes, name_span);
    attribute::validate::callable(
        config,
        &attributes,
        !prototype.generics.is_empty(),
        name_span,
    );
    for (argument, span) in &prototype.owner_args {
        if let TempType::Path(path) = argument
            && let [name] = path.segments.as_slice()
            && !prototype.generics.iter().any(|param| param.name == *name)
            && symbols.named_type(config, name).is_none()
        {
            prototype
                .generics
                .push(crate::parser::out::TempGenericParam {
                    receiver_slot: None,
                    specialization: None,
                    const_type: None,
                    name: name.clone(),
                    name_span: *span,
                    constraint: None,
                    argument_owner: None,
                    constraint_args: vec![],
                });
        }
    }
    let owner_name = prototype
        .owner
        .as_ref()
        .map(|(path, _)| config.symbol_name(&SymbolName::path(&path.segments)));
    let name = SymbolName::callable(owner_name.as_deref(), &prototype.name);
    bindings::args_parameter(config, &prototype.params, &mut prototype.generics, symbols);
    let (type_params, const_generics) =
        super::const_generic::split(config, prototype.generics, symbols);
    let (generics, generic_map, types) =
        bindings::generics(config, "interface", &name, type_params, symbols);
    let environment = prototype
        .params
        .iter()
        .filter(|param| param.environment)
        .count();
    let contract = super::contract::Contract::signature(
        &prototype.writes,
        &prototype.params,
        prototype.return_type.as_ref().map(|r| &r.0),
        prototype
            .receiver
            .present()
            .then_some(prototype.receiver_slot),
    );
    let parameter_bindings = prototype
        .params
        .iter()
        .map(|param| (param.name_span, param.binding))
        .collect();
    let (params, ret_type) = bindings::signature(
        config,
        prototype.params,
        prototype.return_type,
        &types,
        symbols,
    );

    let (public, mut exported) = match prototype.visibility {
        TempVisibility::Public => (true, false),
        TempVisibility::Private => (false, false),
        TempVisibility::Export => (false, true),
        TempVisibility::Api => (true, true),
    };
    if exported
        && attributes
            .iter()
            .any(|attribute| matches!(attribute, FuncAttribute::Interrupt(_)))
    {
        config.submit_error(
            CompileError::IllegalUse(crate::diagnostic::error::IllegalUseError::InterruptExport),
            name_span,
        );
    }

    let owner = prototype
        .owner
        .and_then(|(path, span)| {
            crate::ast::types::resolve_type_with_bindings(
                config,
                (
                    if prototype.owner_args.is_empty() {
                        TempType::Path(path)
                    } else {
                        TempType::Generic {
                            base: path,
                            args: prototype.owner_args,
                        }
                    },
                    span,
                ),
                symbols,
                &types,
            )
        })
        .unwrap_or(TypeIndex::empty());
    if attributes.contains(&FuncAttribute::Unlock)
        && (prototype.receiver != crate::parser::out::ReceiverKind::Exclusive
            || !owner.is_async(symbols)
            || attribute::validate::unit_origin(owner, symbols)
                .is_none_or(|(file, _)| file != config.file_id()))
    {
        config.submit_error(
            CompileError::IllegalUse(crate::diagnostic::error::IllegalUseError::InvalidUnlock),
            name_span,
        );
    }
    let mut operators = attributes.iter().filter_map(|attribute| match attribute {
        FuncAttribute::Operator(operator) => Some(operator),
        _ => None,
    });
    if let Some(operator) = operators.next()
        && !config.is_poisoned()
    {
        if operators.next().is_some() {
            attribute::invalid_operator(
                config,
                name_span,
                "a method can implement only one operator",
            );
        } else {
            exported = attribute::validate::operator(
                config,
                symbols,
                owner,
                &params[..params.len() - environment],
                ret_type,
                operator,
                public,
                prototype.receiver,
                name_span,
            );
        }
    }
    let name = if owner.is_empty() {
        name
    } else {
        let ty = symbols.get_type(owner).unqualified(symbols);
        let owner = match ty {
            types::CompileType::Unit(unit) => unit
                .application
                .as_ref()
                .filter(|app| !app.concrete)
                .map(|app| app.template_name.clone())
                .unwrap_or_else(|| ty.format(symbols)),
            _ => ty.format(symbols),
        };
        SymbolName::callable(Some(&owner), &prototype.name)
    };

    if !owner.is_empty()
        && let types::CompileType::Unit(unit) = symbols.get_type(owner).unqualified(symbols)
    {
        use crate::ast::attribute::UnitAttribute;
        if unit.attributes.contains(&UnitAttribute::Cabi) {
            attribute::validate::reject(
                config,
                crate::diagnostic::error::CAbiError::UnitHasInterface,
                name_span,
            );
        }
        if unit.attributes.contains(&UnitAttribute::Unsafe)
            && attribute::validate::unit_origin(owner, symbols)
                .is_some_and(|(file, _)| file == config.file_id())
        {
            attributes.insert(FuncAttribute::Unsafe);
        }
    }
    attribute::validate::parameters(config, &attributes, &params, symbols, name_span);
    super::linear::build::environment::validate(config, &params, environment, symbols, name_span);
    let mut params = params;
    let mut parameter_bindings: Vec<_> = parameter_bindings;
    let receiver = receiver_type(prototype.receiver, owner, symbols);
    if let Some(ty) = receiver {
        use crate::parser::out::{ParamBinding, ReceiverKind};
        let binding = if prototype.receiver == ReceiverKind::MutableValue {
            ParamBinding::Var
        } else {
            ParamBinding::Val
        };
        params.insert(0, (ty, "self".into()));
        parameter_bindings.insert(0, (prototype.receiver_span.unwrap_or(name_span), binding));
    }
    (
        InterfaceSymbol {
            span: name_span,
            name,
            params,
            contract,
            parameter_bindings,
            environment,
            ret_type,
            const_generics,
            generics,
            generic_map: generic_map,
            attributes,
            public,
            exported,
            macro_generated: prototype.macro_generated,
            has_receiver: receiver.is_some(),
            owner: owner,
        },
        name_span,
    )
}

pub(crate) fn build_interface(
    config: &mut Config,
    index: InterfaceIndex,
    prototype: Option<Scope>,
    symbols: &mut dyn Resolution,
) -> Interface {
    let symbol = symbols.get_interface_regular(index).clone();
    let parameters =
        bindings::source_parameters(&symbol.params, &symbol.parameter_bindings, symbols);
    let (body, tail) = if let Some(prototype) = prototype {
        let mut context = bindings::context(
            config,
            EnumBool::True(index),
            &parameters,
            &symbol.generic_map,
            &HashMap::new(),
            symbol.span,
        );
        context.register_environment_parameters(&parameters, symbol.environment);
        let parsed =
            StatementBuilder::parse_scope_with_tail(config, prototype, symbols, &mut context);
        bindings::warn_mut_parameters(config, &context, &parameters, symbols);
        parsed
    } else {
        (Vec::new(), None)
    };

    StatementBuilder::warn_unused(&body, config);
    checked_interface(index, body, tail, parameters, symbols, config)
}

fn checked_interface(
    index: InterfaceIndex,
    body: Vec<Statement>,
    tail: Option<Span>,
    parameters: Vec<VariableId>,
    symbols: &dyn SymbolLookup,
    config: &mut Config,
) -> Interface {
    let symbol = symbols.get_interface_regular(index);
    let span = symbol.span;
    #[cfg(test)]
    let syntax_body = body.clone();
    let elir = plan_checked_body(
        config,
        symbols,
        body,
        parameters,
        &symbol.contract,
        symbol.ret_type,
        tail.unwrap_or(span),
    );
    let result = Interface::new(span, index, elir);
    #[cfg(test)]
    let result = result.with_test_body(syntax_body);
    result
}

fn plan_checked_body(
    config: &mut Config,
    symbols: &dyn SymbolLookup,
    body: Vec<Statement>,
    parameters: Vec<VariableId>,
    contract: &super::contract::Contract,
    return_type: Option<TypeIndex>,
    span: Span,
) -> Result<Arc<super::linear::LinearBody>, super::linear::ElirError> {
    if config.is_poisoned() {
        return Err(super::linear::ElirError { span });
    }
    let mut elir = super::linear::LinearBody::from_statements(body)?;
    elir.parameters = parameters;
    elir.contract = contract.clone();
    elir.return_type = return_type;
    // Successful compile-time calls have already been replaced with data.
    // Editor analysis defers evaluation, and the host bridge calls the entry.
    if !config.ctfe_worker() && config.semantic_index().is_none() {
        for call in elir.calls() {
            if let super::linear::Callee::Function(index) = call.callee
                && symbols.get_function_regular(*index).constant
            {
                config.submit_error(
                    CompileError::IllegalUse(
                        crate::diagnostic::error::IllegalUseError::ConstantEvaluation {
                            reason: "const functions cannot be called at runtime".into(),
                        },
                    ),
                    call.span,
                );
                return Err(super::linear::ElirError { span: call.span });
            }
        }
    }
    if return_type.is_some() && !super::linear::tail_return::check(&elir, symbols) {
        use crate::diagnostic::error::IllegalUseError;
        config.submit_error(
            CompileError::IllegalUse(IllegalUseError::TailReturnRequired),
            span,
        );
        return Err(super::linear::ElirError { span });
    }
    Ok(Arc::new(elir))
}

#[cfg(test)]
mod tests;
