//! Resolve global initial values before bodies, then validate runtime calls on checked EIR.
use super::*;
use crate::ast::{
    attribute::FuncAttribute,
    linear::{CallGraph, Callable, Callee},
    symbols::PathSymbol,
    types::unit_type::resource::releases,
};
use crate::ast::{statement::Binding, symbols::Resolution, types::ValueType};
use crate::diagnostic::error::IllegalUseError;
use crate::parser::out::TempPath;
use crate::parser::out::{Span, Spanned, TempCallee, TempExpr};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq)]
enum State {
    Pending,
    Active,
    Done,
}

fn dependencies(
    expr: &Spanned<TempExpr>,
    names: &HashMap<String, usize>,
    out: &mut Vec<(usize, Span)>,
) {
    use TempExpr::*;
    let mut visit = |e: &Spanned<TempExpr>| dependencies(e, names, out);
    match &expr.0 {
        Path(path) => {
            if let Some(&i) = names.get(&path.segments.join("::")) {
                out.push((i, expr.1));
            }
        }
        Group(v)
        | Unary { value: v, .. }
        | MacroLiteral { literal: v, .. }
        | MacroRequire { value: v, .. }
        | MacroAutoCall { value: v, .. }
        | Member { base: v, .. } => visit(v),
        MacroMember { base, binding, .. } => {
            visit(base);
            visit(binding);
        }
        Call { callee, args } => {
            if let TempCallee::Expr(e) = callee {
                visit(e);
            }
            args.iter().for_each(visit);
        }
        Binary { operands: v, .. }
        | Array(v)
        | Init { values: v, .. }
        | MacroCall { args: v, .. } => v.iter().for_each(visit),
        Literal { .. } | MacroContain { .. } => {}
    }
}

pub(super) fn declare(config: &mut Config, symbols: &mut dyn Resolution, globals: Vec<TempVar>) {
    let names = globals
        .iter()
        .enumerate()
        .flat_map(|(i, v)| [(v.name.clone(), i), (config.symbol_name(&v.name), i)])
        .collect();
    let deps: Vec<_> = globals
        .iter()
        .map(|v| {
            let mut d = vec![];
            dependencies(&v.initializer, &names, &mut d);
            d
        })
        .collect();
    for (var, refs) in globals.iter().zip(&deps) {
        if var.exported && var.value_type == ValueType::Final {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::ExportGlobalVal),
                var.name_span,
            );
            return;
        }
        if let Some(&(_, span)) = refs
            .iter()
            .find(|(i, _)| globals[*i].value_type == ValueType::Final)
        {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::GlobalValDependency),
                span,
            );
            return;
        }
    }
    let mut states = vec![State::Pending; globals.len()];
    let mut pending: Vec<_> = globals.into_iter().map(Some).collect();
    let mut dynamic = Vec::new();
    symbols.local_mut().global_initializers = Ok(Default::default());
    // Walk dependencies without using the Rust stack for long forward chains.
    let mut stack: Vec<_> = (0..pending.len()).rev().map(|i| (i, 0usize)).collect();
    while let Some((order, next)) = stack.pop() {
        if config.is_poisoned() {
            return;
        }
        if matches!(states[order], State::Done) {
            continue;
        }
        states[order] = State::Active;
        if let Some(&(dep, span)) = deps[order].get(next) {
            match states[dep] {
                State::Pending => {
                    stack.push((order, next));
                    stack.push((dep, 0));
                }
                State::Active => {
                    let reason = "cyclic global initializer";
                    config.submit_error(
                        CompileError::IllegalUse(IllegalUseError::ConstantEvaluation {
                            reason: reason.into(),
                        }),
                        span,
                    );
                    return;
                }
                _ => stack.push((order, next + 1)),
            }
            continue;
        }
        let mut variable = pending[order].take().unwrap();
        let kind = variable.value_type;
        if kind == ValueType::Flex {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::MutableGlobal),
                variable.name_span,
            );
            break;
        }
        let type_span = variable
            .ty
            .as_ref()
            .map_or(variable.initializer.1, |ty| ty.1);
        let qualified = config.symbol_name(&variable.name);
        let name = std::mem::replace(&mut variable.name, qualified);
        if variable.exported {
            symbols.local_mut().exported_globals.insert(name.clone());
        }
        let Some(declaration) = Binding::declare(config, variable, symbols, None) else {
            break;
        };
        if declaration.binding.var_type.is_async(symbols) {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::AsyncStorage),
                type_span,
            );
            break;
        }
        if kind == ValueType::Final
            && declaration.binding.var_type.is_ref(symbols)
            && !declaration.binding.var_type.is_resource(symbols)
        {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::GlobalReference),
                type_span,
            );
            break;
        }

        let binding = &declaration.binding;
        let recipe = declaration
            .global_recipe
            .filter(|_| !binding.var_type.is_resource(symbols));
        let value = binding
            .constant_value()
            .cloned()
            .or_else(|| recipe.and_then(|r| r.materialize(config, symbols)));
        states[order] = State::Done;
        if let Some(value) = value {
            symbols
                .local_mut()
                .global_initializers
                .as_mut()
                .unwrap()
                .static_values
                .insert(binding.name.clone(), value);
        } else {
            dynamic.push((order, binding.clone(), declaration.initializer));
        }
        symbols
            .local_mut()
            .globals
            .insert(name, (order, declaration.binding));
    }
    dynamic.sort_by_key(|entry| entry.0);
    for (_, binding, input) in dynamic {
        match input {
            Ok(input) => symbols
                .local_mut()
                .global_initializers
                .as_mut()
                .unwrap()
                .push(&binding, input),
            Err(err) => {
                symbols.local_mut().global_initializers = Err(err);
                break;
            }
        }
    }
}

impl Callable {
    fn imported_pure(self, symbols: &dyn Resolution) -> bool {
        let file = match self {
            Self::Function(id) => {
                if symbols
                    .get_function_regular(id)
                    .attributes
                    .contains(&FuncAttribute::Ffi)
                {
                    return true;
                }
                id.file_id()
            }
            Self::Interface(id) => id.file_id(),
        };
        symbols
            .table(file)
            .purity
            .get(self.name(symbols))
            .copied()
            .unwrap_or(false)
    }
}

/// Pure here means independent of global val. Propagate failures backwards
/// so a recursive component cannot cache a premature success.
pub(super) fn check(config: &mut Config, symbols: &mut dyn Resolution, functions: &[Function]) {
    let Ok(init) = &symbols.local().global_initializers else {
        return;
    };
    let mut graph = CallGraph::default();
    let mut exports = Vec::new();
    for f in functions {
        if f.eir().is_err() {
            continue;
        }
        let node = graph.insert(f);
        let exported = match node {
            Callable::Function(id) => symbols.get_function_regular(id).exported,
            Callable::Interface(id) => symbols.get_interface_regular(id).exported,
        };
        if exported {
            exports.push(node);
        }
    }
    // A local function can become part of the public surface via an exported alias.
    for alias in &symbols.local().exported_usings {
        let path = TempPath {
            segments: alias.split("::").map(str::to_owned).collect(),
        };
        let node = match symbols.resolve_path(config, &path, None) {
            Some(PathSymbol::Function {
                index,
                generic: false,
            }) => Callable::Function(index),
            Some(PathSymbol::Interface {
                index,
                generic: false,
            }) => Callable::Interface(index),
            _ => continue,
        };
        if graph.body(node).is_some() {
            exports.push(node);
        }
    }
    let mut pending = exports.clone();
    for &(_, rhs) in &init.assignments {
        if let Some(span) = init.body.global_read(rhs) {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::GlobalValDependency),
                span,
            );
            return;
        }
    }
    pending.extend(
        init.body
            .calls()
            .filter_map(|call| Callable::from_call(call.callee)),
    );
    let mut seen = HashSet::new();
    let mut callers: HashMap<Callable, Vec<Callable>> = HashMap::new();
    let mut failures = vec![];
    while let Some(node) = pending.pop() {
        if !seen.insert(node) {
            continue;
        }
        let instance;
        let body = if let Some(body) = graph.body(node) {
            body
        } else if let Some(f) = node.instance(symbols.table(node.file())) {
            instance = f;
            let Ok(body) = instance.eir() else {
                failures.push(node);
                continue;
            };
            body
        } else {
            if !node.imported_pure(symbols) {
                failures.push(node);
            }
            continue;
        };
        if body.mutable_global_span().is_some() {
            failures.push(node);
            continue;
        }
        for release in releases(body, symbols) {
            let child = Callable::Function(release);
            callers.entry(child).or_default().push(node);
            pending.push(child);
        }
        for call in body.calls() {
            let callee = call.callee;
            if matches!(callee, Callee::Indirect { .. }) {
                failures.push(node);
                break;
            }
            if let Some(child) = Callable::from_call(callee) {
                callers.entry(child).or_default().push(node);
                pending.push(child);
            }
        }
    }
    let mut impure = HashSet::new();
    while let Some(node) = failures.pop() {
        if impure.insert(node) {
            failures.extend(callers.remove(&node).unwrap_or_default());
        }
    }
    for call in init.body.calls() {
        let (callee, span) = (call.callee, call.span);
        let name = match Callable::from_call(callee) {
            Some(node) if impure.contains(&node) => node.name(symbols),
            None if matches!(callee, Callee::Indirect { .. }) => "function pointer",
            _ => continue,
        };
        config.submit_error(
            CompileError::IllegalUse(IllegalUseError::ImpureInitializer { name: name.into() }),
            span,
        );
    }
    for node in exports {
        let name = node.name(symbols).to_owned();
        symbols
            .local_mut()
            .purity
            .insert(name, !impure.contains(&node));
    }
}
