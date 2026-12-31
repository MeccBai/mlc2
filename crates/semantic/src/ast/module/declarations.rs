use super::*;
use crate::ast::symbols::Resolution;
use crate::ast::{
    arena::get_ident,
    function::{FuncSymbol, InterfaceSymbol, TemplateBody},
    types::{CompileType, EnumType, UnitType},
};
use crate::parser;
use mlc_type::CompileType::Unit;

pub(super) fn parse(
    mut config: &mut Config,
    mut symbols: &mut dyn Resolution,
    temp_ast: TempModule,
) -> PendingBodies {
    let source_spans: std::collections::HashMap<_, _> = temp_ast
        .iter()
        .filter_map(|(item, span)| {
            let name_span = match item {
                parser::TempGlobalStmt::Func(function) => function.symbol.name_span,
                parser::TempGlobalStmt::Interface(function) => function.symbol.name_span,
                _ => return None,
            };
            Some((name_span.start, *span))
        })
        .collect();
    let (enums, mut units, funcs, temp_generics, imports, globals, usings, interfaces) =
        super::deferred::split(temp_ast);

    imports.into_iter().for_each(|_import| {});

    enums.iter().cloned().for_each(|temp_enum| {
        let (enum_type, _span) = EnumType::new(
            &config,
            temp_enum,
            symbols.get_base(crate::ast::types::base_type::DataType::Integer, 32, true),
        );
        let ident = get_ident(&enum_type.name);
        symbols.insert_type(ident, CompileType::Enum(enum_type));
    });

    for alias in usings {
        let parser::out::TempType::Path(path) = &alias.target.0 else {
            unreachable!("collect_names validated using targets")
        };
        let name = path.segments.join("::");
        if alias.macro_target
            || symbols
                .current_symbols()
                .contains_name(&config.symbol_name(&name))
            || symbols.current_symbols().contains_name(&name)
            || symbols.named_export(config, &name).is_some()
            || symbols.named_type(config, &name).is_some()
            || (path.segments.len() > 1 && symbols.enum_value(config, path).is_ok())
            || ((path.segments.len() == 1 || path.segments[0] == "str")
                && crate::ast::builtins::lookup(&name).is_some())
        {
            continue;
        }
        config.submit_error(
            CompileError::Resolve(crate::diagnostic::error::ResolveError::UnknownUsingTarget {
                name,
            }),
            alias.target.1,
        );
        return PendingBodies {
            globals,
            functions: Vec::new(),
            interfaces: Vec::new(),
        };
    }

    let unit_indexs = units
        .iter_mut()
        .map(|temp_unit| {
            temp_unit.name = config.symbol_name(&temp_unit.name);
            let ident = get_ident(&temp_unit.name);
            // Generic instance names can reference this type before its fields are resolved.
            let mut temp = UnitType::empty();
            temp.resource = temp_unit.resource.clone().map(Into::into);
            temp.name = temp_unit.name.clone();
            if temp_unit.generics.is_empty() {
                EnumBool::True(symbols.insert_type(ident, CompileType::Unit(temp)))
            } else {
                EnumBool::False(symbols.edit_symbols().insert_unit(ident, temp))
            }
        })
        .collect::<Vec<_>>();

    crate::ast::constraints::declare(config, symbols, temp_generics);

    let unit_spans: Vec<_> = units.iter().map(|unit| unit.name_span).collect();
    unit_indexs
        .iter()
        .cloned()
        .zip(units.into_iter())
        .for_each(|(index, temp)| {
            if config.is_poisoned() {
                return;
            }
            match index {
                EnumBool::True(unit_index) => {
                    let (unit, span) = UnitType::finalize(&mut config, temp, &mut symbols);
                    symbols.edit_symbols().set_type(&unit_index, Unit(unit));
                    UnitType::check_layout(unit_index, config, symbols, span);
                }
                EnumBool::False(unit_index) => {
                    let (unit, span) = UnitType::finalize(&mut config, temp, &mut symbols);
                    if !config.is_poisoned() {
                        crate::ast::gsir::verify::unit_projections(config, symbols, &unit, span);
                    }
                    symbols.edit_symbols().set_unit(&unit_index, unit);
                }
            }
        });

    for (index, span) in unit_indexs.into_iter().zip(unit_spans) {
        if config.is_poisoned() {
            break;
        }
        let unit = match index {
            EnumBool::True(index) => match symbols.get_type(index).unqualified(symbols) {
                Unit(unit) => unit,
                _ => unreachable!("registered Unit declaration"),
            },
            EnumBool::False(index) => symbols.get_generic_unit(index),
        };
        crate::ast::types::visibility::check_unit(config, symbols, unit, span);
    }

    if !config.is_poisoned() {
        crate::ast::types::unit_type::prepare_deconstructs(symbols);
    }

    let temp_funcs = funcs
        .into_iter()
        .filter_map(|temp_func| {
            if config.is_poisoned() {
                return None;
            }
            let (symbol, body) = temp_func.split();
            let suppressed = symbol.attributes.iter().any(|a| a == "no_warning");
            let (mut symbol, name_span) = config.with_warning_scope(suppressed, |config| {
                crate::ast::function::bind_function(config, symbol, &mut symbols)
            });
            if symbol.exported && !config.is_poisoned() {
                crate::ast::types::visibility::check_exported_types(
                    config,
                    symbols,
                    symbol
                        .params
                        .iter()
                        .map(|(ty, _)| *ty)
                        .chain(symbol.ret_type),
                    name_span,
                );
            }
            if !config.is_poisoned()
                && let Some(index) = config.semantic_index()
                && (!symbol.contract.writes.is_empty() || !symbol.contract.implicit()
                    || symbol
                        .ret_type
                        .is_some_and(|ty| mlc_core::carries(ty, &*symbols)))
            {
                index.push(crate::ast::semantic::Occurrence {
                    symbol: Some(symbol.name.clone()),
                    span: name_span,
                    ty: crate::ast::semantic::function_signature(
                        &symbol.name,
                        symbol.constant,
                        &symbol.generics,
                        &symbol.params,
                        symbol.ret_type,
                        &symbol.contract,
                        &*symbols,
                    ),
                    kind: "function",
                    definition: Some((config.file_id(), name_span)),
                    parameters: vec![],
                });
            }
            symbol.span = source_spans
                .get(&name_span.start)
                .copied()
                .filter(|span| span.start < span.end)
                .unwrap_or(name_span);
            let ident = get_ident(&symbol.name);
            // The entry wrapper publishes immutable arguments before global
            // initializers run. This does not make them available to CTFE.
            if config.builtin_module() == Some(crate::ast::builtins::BuiltinModule::Env) {
                symbols.edit_symbols().set_purity(symbol.name.clone(), true);
            }
            let index = if symbol.has_generics() {
                let template = body.as_ref().map(|scope| {
                    if let Some((params, _)) = &symbol.const_signature {
                        let names = params.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
                        TemplateBody::bind_names(scope, &names)
                    } else {
                        TemplateBody::bind(scope, &symbol.params)
                    }
                });
                let index = symbols
                    .edit_symbols()
                    .insert_generic_function(ident, symbol);
                if let Some(scope) = template {
                    symbols.edit_symbols().store_function_template(index, scope);
                }
                EnumBool::False(index)
            } else {
                EnumBool::True(symbols.edit_symbols().insert_function(ident, symbol))
            };
            Some((index, body))
        })
        .collect::<Vec<_>>();

    let temp_interfaces = interfaces
        .into_iter()
        .filter_map(|temp_interface| {
            if config.is_poisoned() {
                return None;
            }
            let (symbol, body) = temp_interface.split();
            if symbol.owner.is_some() && symbol.name == "deconstruct" {
                config.submit_error(
                    crate::diagnostic::error::CompileError::IllegalUse(
                        crate::diagnostic::error::IllegalUseError::ReservedDeconstruct,
                    ),
                    symbol.name_span,
                );
                return None;
            }
            let suppressed = symbol.attributes.iter().any(|a| a == "no_warning");
            let (mut symbol, name_span) = config.with_warning_scope(suppressed, |config| {
                crate::ast::function::bind_interface(config, symbol, &mut symbols)
            });
            let overload = if config.is_poisoned() {
                return None;
            } else {
                use crate::ast::attribute::{
                    FuncAttribute, invalid_operator, validate::unit_origin,
                };
                let key = symbol.attributes.iter().find_map(|attribute| {
                    let FuncAttribute::Operator(operator) = attribute else {
                        return None;
                    };
                    let (_, owner) =
                        unit_origin(symbol.owner, symbols).expect("validated operator owner");
                    // All receiver modes share one invocation slot and signature.
                    let slot = if operator.is_call() {
                        mlc_syntax::operators::Operator::Call
                    } else {
                        operator.clone()
                    };
                    Some((owner.to_owned(), slot))
                });
                if let Some((owner, operator)) = &key
                    && !matches!(
                        operator,
                        mlc_syntax::operators::Operator::Index
                            | mlc_syntax::operators::Operator::IndexMut
                    )
                    && symbols
                        .current_symbols()
                        .operators()
                        .contains_key(&(owner.clone(), operator.clone()))
                {
                    invalid_operator(
                        config,
                        name_span,
                        format!("{owner} already has an overload for {operator:?}"),
                    );
                    return None;
                }
                key
            };
            if symbol.exported && !config.is_poisoned() {
                crate::ast::types::visibility::check_exported_types(
                    config,
                    symbols,
                    std::iter::once(symbol.owner)
                        .chain(symbol.params.iter().map(|(ty, _)| *ty))
                        .chain(symbol.ret_type),
                    name_span,
                );
            }
            if !config.is_poisoned()
                && let Some(index) = config.semantic_index()
                && (!symbol.contract.writes.is_empty() || !symbol.contract.implicit()
                    || symbol
                        .ret_type
                        .is_some_and(|ty| mlc_core::carries(ty, &*symbols)))
            {
                index.push(crate::ast::semantic::Occurrence {
                    symbol: Some(symbol.name.clone()),
                    span: name_span,
                    ty: crate::ast::semantic::interface_signature(&symbol, &*symbols),
                    kind: "method",
                    definition: Some((config.file_id(), name_span)),
                    parameters: vec![],
                });
            }
            symbol.span = source_spans
                .get(&name_span.start)
                .copied()
                .filter(|span| span.start < span.end)
                .unwrap_or(name_span);
            let ident = get_ident(&symbol.name);
            let index = if symbol.has_generics() {
                let template = body
                    .as_ref()
                    .map(|scope| TemplateBody::bind(scope, &symbol.params));
                let index = symbols
                    .edit_symbols()
                    .insert_generic_interface(ident, symbol);
                if let Some(scope) = template {
                    symbols
                        .edit_symbols()
                        .store_interface_template(index, scope);
                }
                EnumBool::False(index)
            } else {
                EnumBool::True(symbols.edit_symbols().insert_interface(ident, symbol))
            };
            if let Some(key) = overload {
                let entry = match index {
                    EnumBool::True(index) => (index, false),
                    EnumBool::False(index) => (index, true),
                };
                symbols.edit_symbols().add_operator(key, entry);
            }
            Some((index, body))
        })
        .collect::<Vec<_>>();

    if !config.is_poisoned() {
        crate::ast::attribute::validate::deref_pairs(config, symbols);
    }

    for prototype in enums {
        use crate::ast::operand::ConstValue;
        use crate::ast::types::{base_type::DataType, resolve_type};
        let index = symbols
            .current_symbols()
            .type_by_name(&get_ident(&config.symbol_name(&prototype.name)))
            .unwrap();
        let underlying = match prototype.underlying.clone() {
            Some(ty) => match resolve_type(config, ty, symbols, None) {
                Some(ty) => ty,
                None => continue,
            },
            None => symbols.get_base(DataType::Integer, 32, true),
        };
        let mut visited = std::collections::HashSet::from([index]);
        let mut cursor = underlying;
        let mut recursive = false;
        loop {
            if !visited.insert(cursor) {
                recursive = true;
                break;
            }
            match symbols.get_type(cursor).unqualified(symbols) {
                CompileType::Enum(e) => cursor = e.underlying,
                _ => break,
            }
        }
        if recursive {
            config.submit_error(
                crate::diagnostic::error::CompileError::IllegalUse(
                    crate::diagnostic::error::IllegalUseError::InvalidBuiltinArgument {
                        name: "recursive enum".into(),
                    },
                ),
                prototype.name_span,
            );
            continue;
        }
        let mut enumeration = match symbols.get_type(index).unqualified(symbols) {
            CompileType::Enum(e) => e.clone(),
            _ => unreachable!(),
        };
        enumeration.underlying = underlying;
        symbols
            .edit_symbols()
            .set_type(&index, CompileType::Enum(enumeration.clone()));
        for (ordinal, (_, span)) in prototype.variants.iter().enumerate() {
            use crate::ast::linear::{ConstantData, build};
            let value = if let Some(value) = prototype.values.get(ordinal).cloned().flatten() {
                let Ok(value) = build::resolve_as(config, value, underlying, symbols, None) else {
                    break;
                };
                if !value.has_constant_recipe() {
                    config.submit_error(
                        crate::diagnostic::error::CompileError::IllegalUse(
                            crate::diagnostic::error::IllegalUseError::InvalidBuiltinArgument {
                                name: "enum constant".into(),
                            },
                        ),
                        *span,
                    );
                    break;
                }
                let Ok((_, constant)) = build::prepare(config, value, underlying, *span, symbols)
                else {
                    break;
                };
                let Some(value) = constant.and_then(|value| value.materialize(config, symbols))
                else {
                    if !config.is_poisoned() {
                        config.submit_error(
                            crate::diagnostic::error::CompileError::IllegalUse(
                                crate::diagnostic::error::IllegalUseError::NonConstantInitializer,
                            ),
                            *span,
                        );
                    }
                    break;
                };
                value
            } else {
                ConstantData::Scalar(ConstValue {
                    value: ordinal.to_string(),
                    ty: underlying,
                })
            };
            if enumeration.propagate
                && enumeration
                    .values
                    .first()
                    .is_some_and(|ok| ok.matches_pattern(&value))
            {
                config.submit_error(
                    crate::diagnostic::error::CompileError::IllegalUse(
                        crate::diagnostic::error::IllegalUseError::ControlValue {
                            reason: "Propagation enum values must be distinct".into(),
                        },
                    ),
                    *span,
                );
                break;
            }
            enumeration.values.push(value);
            symbols
                .edit_symbols()
                .set_type(&index, CompileType::Enum(enumeration.clone()));
        }
    }
    if !config.is_poisoned() {
        crate::ast::specialization::finish(config, symbols);
        symbols.edit_symbols().declare_functions();
        crate::ast::types::unit_type::resource::bind_declarations(config, symbols);
    }
    let globals = if config.is_poisoned() {
        globals
    } else {
        crate::ast::dispatch::tables(config, symbols, globals)
    };
    PendingBodies {
        globals,
        functions: temp_funcs,
        interfaces: temp_interfaces,
    }
}

use crate::ast::ops::*;
use crate::ast::types::EnumBinding;
