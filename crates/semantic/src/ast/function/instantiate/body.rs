use crate::ast::statement::StatementBuilder;
use crate::ast::symbols::{BindingLookup, FlowContext, Resolution};
use std::collections::HashMap;

use super::InstantiationActives;
use crate::ast::function::TemplateBody;
use crate::ast::{
    GenericIndex, TypeIndex,
    arena::{FuncIndex, InterfaceIndex},
    config::Config,
    function::{FuncBody, Interface, bindings},
    linear::VariableId,
    statement::Statement,
    symbols::{EnumBool, SymbolTable},
};
use crate::parser::out::Span;
use std::sync::Arc;

fn build_body(
    config: &mut Config,
    scope: Option<Arc<TemplateBody>>,
    belong: EnumBool<InterfaceIndex, FuncIndex>,
    parameters: &[VariableId],
    generic_map: &HashMap<String, GenericIndex>,
    generics: &HashMap<GenericIndex, TypeIndex>,
    symbols: &mut dyn Resolution,
    actives: &InstantiationActives,
    span: Span,
) -> (Vec<Statement>, Option<Span>) {
    let Some(scope) = scope else {
        return (Vec::new(), None);
    };
    let types = generic_map
        .iter()
        .filter_map(|(name, index)| generics.get(index).map(|ty| (name.clone(), *ty)))
        .collect();
    let mut context = bindings::context(config, belong, parameters, generic_map, &types, span);
    let environment = match *context.belong() {
        EnumBool::False(index) => symbols.get_function_regular(index).environment,
        EnumBool::True(index) => symbols.get_interface_regular(index).environment,
    };
    context.register_environment_parameters(parameters, environment);
    for (name, (ty, value)) in config.const_arguments().clone() {
        context.insert_parameter(
            config,
            std::sync::Arc::new(crate::ast::statement::Binding {
                constant: crate::ast::statement::BindingConstant::Value(value),
                usage: Default::default(),
                declaration_span: span,
                name,
                var_type: ty,
            }),
            span,
        );
    }
    context.set_instantiation_actives(actives.clone());
    let (body, tail) = match scope.as_ref() {
        TemplateBody::Gsir(program) => {
            crate::ast::gsir::body(config, program, symbols, &mut context)
        }
        TemplateBody::Macro(syntax) => {
            StatementBuilder::parse_scope_with_tail(config, syntax.clone(), symbols, &mut context)
        }
    };
    let mut declared = parameters;
    if let EnumBool::False(index) = *context.belong() {
        let slots = &symbols.get_function_regular(index).macro_reads;
        let (fixed, args) = parameters.split_at(parameters.len() - slots.len());
        for (slot, parameter) in slots.iter().zip(args) {
            let shared = context
                .lookup(&parameter.name)
                .is_some_and(|binding| binding.usage.only_shared_reads());
            slot.set(shared).unwrap();
        }
        declared = fixed;
    }
    bindings::warn_mut_parameters(config, &context, declared, symbols);
    StatementBuilder::warn_unused(&body, config);
    (body, tail)
}

fn parameter_bindings(
    map: &HashMap<String, GenericIndex>,
    params: &[(TypeIndex, String)],
    symbols: &dyn Resolution,
) -> HashMap<String, GenericIndex> {
    let mut map = map.clone();
    if let Some((ty, name)) = params.last()
        && !ty.is_empty()
        && let Some(id) = crate::ast::types::pack::parameter(*ty, symbols)
    {
        map.insert(format!("$args:{name}"), id);
    }
    map
}

pub(super) fn instantiate_function(
    config: &mut Config,
    symbol: FuncIndex,
    template: FuncIndex,
    generics: &HashMap<GenericIndex, TypeIndex>,
    symbols: &mut dyn Resolution,
    actives: &InstantiationActives,
    span: Span,
) -> FuncBody {
    let concrete = symbols.get_function_regular(symbol).clone();
    let parameters =
        bindings::source_parameters(&concrete.params, &concrete.parameter_bindings, symbols);
    let prototype = symbols.get_function(template, true);
    let generic_map = parameter_bindings(&prototype.generic_map, &prototype.params, symbols);
    let scope = symbols
        .symbols_in(template.file_id())
        .function_template(&template)
        .cloned();
    let (body, tail) = build_body(
        config,
        scope,
        EnumBool::False(symbol),
        &parameters,
        &generic_map,
        generics,
        symbols,
        actives,
        span,
    );
    super::super::checked_function(symbol, body, tail, parameters, symbols, config)
}

pub(super) fn instantiate_interface(
    config: &mut Config,
    symbol: InterfaceIndex,
    template: InterfaceIndex,
    generics: &HashMap<GenericIndex, TypeIndex>,
    symbols: &mut dyn Resolution,
    actives: &InstantiationActives,
    span: Span,
) -> Interface {
    let concrete = symbols.get_interface_regular(symbol).clone();
    let prototype = symbols.get_interface(template, true);
    let generic_map = parameter_bindings(&prototype.generic_map, &prototype.params, symbols);
    let scope = symbols
        .symbols_in(template.file_id())
        .interface_template(&template)
        .cloned();
    let parameters =
        bindings::source_parameters(&concrete.params, &concrete.parameter_bindings, symbols);
    let (body, tail) = build_body(
        config,
        scope,
        EnumBool::True(symbol),
        &parameters,
        &generic_map,
        generics,
        symbols,
        actives,
        span,
    );
    super::super::checked_interface(symbol, body, tail, parameters, symbols, config)
}
