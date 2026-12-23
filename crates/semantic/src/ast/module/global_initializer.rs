//! Resolve global initial values before function bodies are analyzed.
use super::*;
use crate::ast::{statement::Binding, symbols::Resolution, types::ValueType};
use crate::diagnostic::error::IllegalUseError;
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
        Control(stmt) => {
            use mlc_syntax::parser::visit::{Visit, Visitor};
            struct Paths<'a>(&'a HashMap<String, usize>, &'a mut Vec<(usize, Span)>, Span);
            impl Visitor for Paths<'_> {
                fn path(&mut self, path: &crate::parser::out::TempPath) {
                    if let Some(&i) = self.0.get(&path.segments.join("::")) {
                        self.1.push((i, self.2));
                    }
                }
            }
            stmt.visit(&mut Paths(names, out, expr.1));
        }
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
    *symbols.edit_symbols().initializers() = Ok(Default::default());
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
            symbols.edit_symbols().export_global(name.clone());
        }
        let Some(declaration) =
            crate::ast::statement::variable::declare(config, variable, symbols, None)
        else {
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
                .edit_symbols()
                .initializers()
                .as_mut()
                .unwrap()
                .static_values
                .insert(binding.name.clone(), value);
        } else {
            dynamic.push((order, binding.clone(), declaration.initializer));
        }
        symbols
            .edit_symbols()
            .store_global(name, (order, declaration.binding));
    }
    dynamic.sort_by_key(|entry| entry.0);
    for (_, binding, input) in dynamic {
        match input {
            Ok(input) => symbols
                .edit_symbols()
                .initializers()
                .as_mut()
                .unwrap()
                .push(&binding, input),
            Err(err) => {
                *symbols.edit_symbols().initializers() = Err(err);
                break;
            }
        }
    }
}
