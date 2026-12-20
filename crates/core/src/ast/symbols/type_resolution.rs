use crate::ast::{
    TypeIndex,
    arena::get_ident,
    symbol_name::SymbolName,
    symbols::Resolution,
    types::{CompileType, RefType, TypeContext, resolve_type_with_bindings},
};
use crate::diagnostic::error::{CompileError, ResolveError};
use crate::parser::out::{Spanned, TempType};
use std::collections::HashMap;
pub(crate) fn generic_unit(
    config: &crate::ast::Config,
    path: &String,
    symbols: &(impl Resolution + ?Sized),
) -> Option<crate::ast::generic::UnitIndex> {
    let name = config.symbol_name(path);
    symbols
        .local()
        .generics
        .units
        .get_by_name(&name)
        .or_else(|| symbols.local().generics.units.get_by_name(path))
        .or_else(|| match symbols.named_export(config, path) {
            Some(crate::ast::symbols::ExportSymbol::GenericUnit(index)) => Some(index),
            _ => None,
        })
        .or_else(|| {
            symbols.using_target(config, path).and_then(|name| {
                symbols
                    .local()
                    .generics
                    .units
                    .get_by_name(&name)
                    .or_else(|| {
                        symbols
                            .local()
                            .generics
                            .units
                            .get_by_name(&config.symbol_name(&name))
                    })
                    .or_else(|| match symbols.named_export(config, &name) {
                        Some(crate::ast::symbols::ExportSymbol::GenericUnit(index)) => Some(index),
                        _ => None,
                    })
            })
        })
}

pub(crate) fn resolve_type(
    config: &mut crate::ast::Config,
    temp: Spanned<TempType>,
    symbols: &mut dyn Resolution,
    bindings: &dyn TypeContext,
) -> Option<TypeIndex> {
    if config.is_poisoned() {
        return None;
    }
    let (temp, span) = temp;
    if let Some(result) =
        crate::ast::dispatch::resolve_pointer(config, &temp, symbols, bindings, span)
    {
        return result;
    }
    let (temp, policy) = match temp {
        TempType::Resource { inner } => match *inner {
            (TempType::Generic { base, mut args }, _) if base.segments == ["Mem"] => (
                TempType::Resource {
                    inner: Box::new(args.remove(0)),
                },
                false,
            ),
            (named @ (TempType::Generic { .. } | TempType::Path(_)), _) => (named, true),
            inner => (
                TempType::Resource {
                    inner: Box::new(inner),
                },
                false,
            ),
        },
        other => (other, false),
    };
    if let TempType::Path(path) | TempType::Generic { base: path, .. } = &temp
        && let Some(ty) = crate::ast::types::MacroType::from_path(&path.segments, None)
    {
        panic!("Macro metadata type {ty} reached runtime type resolution");
    }
    match temp {
        TempType::MutableStr => Some(CompileType::mutable_str(symbols)),
        TempType::ConstStr => {
            let ty = symbols.local_type("str")?;
            Some(ty.with_immutability(true, symbols))
        }
        TempType::Function {
            params,
            returns,
            variadic,
        } => {
            let params = params
                .into_iter()
                .map(|ty| resolve_type_with_bindings(config, ty, symbols, bindings))
                .collect::<Option<Vec<_>>>()?;
            let returns = match returns {
                Some(ty) => Some(resolve_type_with_bindings(config, *ty, symbols, bindings)?),
                None => None,
            };
            Some(crate::ast::types::FunctionType::declare(
                params, returns, variadic, symbols,
            ))
        }
        TempType::InferredResource => {
            config.submit_error(
                CompileError::IllegalUse(
                    crate::diagnostic::error::IllegalUseError::ResourceInferenceRequiresInitializer,
                ),
                span,
            );
            None
        }
        TempType::ConstArgument(_) => {
            crate::ast::const_generic::invalid(config, "Expected a type argument", span);
            None
        }
        TempType::MetaArray {
            element,
            length: (crate::parser::out::TempArrayLength::Path(path), _),
        } if path.segments.len() == 1 && config.const_arguments.contains_key(&path.segments[0]) => {
            let (ty, value) = &config.const_arguments[&path.segments[0]];
            let length = match value {
                crate::ast::linear::ConstantData::Scalar(value) if ty.is_integer(symbols) => {
                    value.value.parse::<usize>().ok()
                }
                _ => None,
            };
            let Some(length) = length else {
                crate::ast::const_generic::invalid(
                    config,
                    "Array length must be a nonnegative integer representable as usize",
                    span,
                );
                return None;
            };
            resolve_type(
                config,
                (TempType::Array { element, length }, span),
                symbols,
                bindings,
            )
        }
        TempType::MetaArray { .. } => {
            config.submit_error(CompileError::IllegalUse(crate::diagnostic::error::IllegalUseError::ConstantEvaluation {
                    reason: "Array length must be resolved to a compile-time integer before type checking".into(),
                }), span);
            None
        }
        TempType::Array { element, length } => {
            let plain_str = matches!(&element.0, TempType::Path(path) if path.segments == ["str"]);
            let element = resolve_type_with_bindings(config, *element, symbols, bindings)?;
            // Array slots store string views. Replacing a view does not mutate its bytes.
            // An explicit `const str` element keeps its write protection.
            let element = if plain_str {
                element.with_immutability(false, symbols)
            } else {
                element
            };
            let array = crate::ast::types::ListType::new(element, length);
            let name = array.format(symbols);
            Some(
                symbols
                    .local_mut()
                    .types
                    .insert(name, CompileType::List(array)),
            )
        }
        TempType::Path(path) => {
            let path = SymbolName::path(&path.segments);
            if policy {
                if let Some(id) = symbols.named_type(config, &path)
                    && matches!(symbols.get_type(id).unqualified(symbols),CompileType::Unit(u) if u.resource.is_some())
                {
                    return Some(id);
                }
                crate::ast::types::unit_type::resource::reject(
                    config,
                    span,
                    format!("expected a resource policy, found `{path}`"),
                );
                return None;
            }
            if path == "str" {
                let ty = symbols.local_type("str")?;
                return Some(ty.with_immutability(true, symbols));
            }
            if let Some(ty) = bindings.resolve_generic(&path, symbols) {
                return Some(ty);
            }
            match symbols.named_type(config, &path) {
                Some(ty)
                    if matches!(symbols.get_type(ty).unqualified(symbols), CompileType::Str) =>
                {
                    Some(ty.with_immutability(true, symbols))
                }
                Some(ty) if matches!(symbols.get_type(ty).unqualified(symbols),CompileType::Unit(u) if u.resource.is_some()) =>
                {
                    crate::ast::types::unit_type::resource::reject(
                        config,
                        span,
                        format!("use res<{path}> to own this resource"),
                    );
                    None
                }
                Some(ty) => Some(ty),
                None => {
                    config.submit_error(CompileError::Resolve(ResolveError::UnknownType), span);
                    None
                }
            }
        }
        TempType::Generic { base, mut args } => {
            let path = SymbolName::path(&base.segments);
            if policy
                && let Some(id) = symbols.named_type(config, &path)
                && let CompileType::Unit(unit) = symbols.get_type(id).unqualified(symbols)
                && unit.resource.is_some()
                && !unit.members.is_empty()
            {
                let handle = unit.members[0].member_type;
                let ty = resolve_type_with_bindings(config, args.remove(0), symbols, bindings)?;
                if handle.type_check(false, &ty, symbols) {
                    return Some(id);
                }
                crate::ast::types::unit_type::resource::reject(
                    config,
                    span,
                    "handle does not match the resource policy",
                );
                return None;
            }
            let index = match generic_unit(config, &path, symbols) {
                Some(index) => index,
                None => {
                    config.submit_error(CompileError::Resolve(ResolveError::UnknownGeneric), span);
                    return None;
                }
            };

            let unit = symbols.get_generic_unit(index).clone();
            if !policy && unit.resource.is_some() {
                crate::ast::types::unit_type::resource::reject(
                    config,
                    span,
                    format!("use res<{path}, HandleType> to own this resource"),
                );
                return None;
            }
            if policy && unit.resource.is_none() {
                crate::ast::types::unit_type::resource::reject(
                    config,
                    span,
                    "expected a resource policy",
                );
                return None;
            }
            if args.len() != unit.generics.len() + unit.const_generics.len() {
                config.submit_error(
                    CompileError::IllegalUse(
                        crate::diagnostic::error::IllegalUseError::GenericCountMismatch,
                    ),
                    span,
                );
                return None;
            }
            let const_args = args.split_off(unit.generics.len());
            let mut resolved = args
                .into_iter()
                .map(|arg| resolve_type_with_bindings(config, arg, symbols, bindings))
                .collect::<Option<Vec<_>>>()?;

            if policy
                && let CompileType::Ref(pattern) = symbols
                    .get_type(unit.members[0].member_type)
                    .unqualified(symbols)
            {
                let CompileType::Ref(handle) = symbols.get_type(resolved[0]).unqualified(symbols)
                else {
                    crate::ast::types::unit_type::resource::reject(
                        config,
                        span,
                        "expected a reference handle",
                    );
                    return None;
                };
                if handle.ownership || handle.mut_base != pattern.mut_base {
                    crate::ast::types::unit_type::resource::reject(
                        config,
                        span,
                        "handle does not match the resource reference pattern",
                    );
                    return None;
                }
                resolved[0] = handle.clone().deref(symbols)?;
            }
            let mut params = HashMap::new();
            for (name, ty) in unit.generics.iter().zip(resolved) {
                let Some(&index) = unit.generic_map.get(name) else {
                    config.submit_error(CompileError::Resolve(ResolveError::UnknownGeneric), span);
                    return None;
                };
                // Match generic inference: strip the outer value qualifier, keeping mut str.
                let ty = if matches!(symbols.get_type(ty).unqualified(symbols), CompileType::Str) {
                    ty.with_immutability(false, symbols)
                } else {
                    ty
                };
                params.insert(index, ty);
            }
            if const_args.is_empty() {
                return unit.instantiation(config, &params, symbols, None, span);
            }
            let concrete = unit
                .generic_map
                .iter()
                .map(|(name, id)| (name.clone(), params[id]))
                .collect::<HashMap<_, _>>();
            let types = crate::ast::symbols::owner::in_owner(
                config,
                symbols,
                index.file_id(),
                unit.exported,
                span,
                |config, symbols| {
                    unit.const_generics
                        .iter()
                        .map(|param| resolve_type(config, param.ty.clone(), symbols, &concrete))
                        .collect::<Option<Vec<_>>>()
                },
            )
            .flatten()?;
            let constants = crate::ast::linear::const_arguments(
                config,
                &unit.const_generics,
                types,
                const_args,
                symbols,
                bindings.statement_context(),
            )?;
            unit.instantiate_with_consts(
                config,
                &params,
                constants,
                symbols,
                None,
                span,
                index.file_id(),
            )
        }
        TempType::Resource { inner } => {
            let index = resolve_type_with_bindings(config, *inner, symbols, bindings)?;
            let CompileType::Ref(reference) = symbols.get_type(index).unqualified(symbols) else {
                config.submit_error(
                    CompileError::IllegalUse(
                        crate::diagnostic::error::IllegalUseError::TypeMismatched {
                            expected: "reference after res".into(),
                            found: index.format(symbols),
                        },
                    ),
                    span,
                );
                return None;
            };
            let reference = reference.clone().owned();
            let name = reference.format(symbols);
            Some(
                symbols
                    .local_mut()
                    .types
                    .insert(get_ident(&name), CompileType::Ref(reference)),
            )
        }
        TempType::Reference { inner, mutable } => {
            let base = resolve_type_with_bindings(config, *inner, symbols, bindings)?;
            let new_ref = match symbols.get_type(base).unqualified(symbols) {
                CompileType::Ref(reference) if !reference.ownership => {
                    RefType::new(reference.base, reference.level + 1, mutable)
                }
                _ => RefType::new(base, 1, mutable),
            };
            let type_str = new_ref.format(symbols);
            Some(
                symbols
                    .local_mut()
                    .types
                    .insert(get_ident(&type_str), CompileType::Ref(new_ref)),
            )
        }
    }
}
