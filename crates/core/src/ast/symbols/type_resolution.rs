use crate::ast::types::pack;
use crate::ast::types::unit_type::tuple;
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
    let (table, config) = symbols.lexical().unwrap_or((symbols.local(), config));
    let lookup = |name: &String| {
        table
            .generics
            .units
            .get_by_name(&config.symbol_name(name))
            .or_else(|| table.generics.units.get_by_name(name))
            .or_else(|| match symbols.named_export(config, name) {
                Some(crate::ast::symbols::ExportSymbol::GenericUnit(index)) => Some(index),
                _ => None,
            })
    };
    lookup(path)
        .or_else(|| {
            symbols
                .using_target(config, path)
                .and_then(|target| lookup(&target))
        })
        // A reflected concrete receiver can belong to the binding module.
        .or_else(|| {
            symbols
                .lexical()
                .and_then(|_| symbols.local().generics.units.get_by_name(path))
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
    if let Some(result) =
        crate::ast::types::callable::query(config, &temp, symbols, Some(bindings), false, false)
    {
        return result;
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
        crate::ast::const_generic::invalid(
            config,
            &format!("Macro metadata type {ty} cannot be used as a runtime type"),
            span,
        );
        return None;
    }
    match temp {
        TempType::Projection(owner, name) => {
            let owner = resolve_type(config, *owner, symbols, bindings)?;
            crate::ast::types::callable::project(owner, name, config, symbols, span)
        }
        TempType::Associated(_, inner) => {
            resolve_type_with_bindings(config, *inner, symbols, bindings)
        }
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
            let mut contract = crate::ast::contract::Contract::new(
                params.iter().map(|p| &p.0),
                returns.as_deref().map(|r| &r.0),
            );
            let params = pack::resolve_slots(config, params, symbols, Some(bindings))?;
            let params = pack::expand_params(params, &mut contract, symbols);
            let returns = match returns {
                Some(ty) => crate::ast::types::callable::returns(config, *ty, symbols, bindings),
                None => None,
            };
            Some(crate::ast::types::FunctionType::declare(
                params, returns, variadic, contract, symbols,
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
            if let [prefix @ .., name] = path.segments.as_slice()
                && !prefix.is_empty()
            {
                let base = SymbolName::path(prefix);
                if let Some(owner) = bindings
                    .resolve_generic(&base, symbols)
                    .or_else(|| symbols.named_type(config, &base))
                {
                    if pack::parameter(owner, symbols).is_some()
                        || matches!(symbols.get_type(owner), CompileType::TypePack(_))
                    {
                        crate::ast::const_generic::invalid(
                            config,
                            "A projected Types pack must be expanded in a type list",
                            span,
                        );
                        return None;
                    }
                    return crate::ast::types::callable::project(
                        owner,
                        name.clone(),
                        config,
                        symbols,
                        span,
                    );
                }
            }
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
                if pack::parameter(ty, symbols).is_some()
                    || matches!(symbols.get_type(ty), CompileType::TypePack(_))
                {
                    crate::ast::const_generic::invalid(
                        config,
                        "A Types pack must be expanded in a type argument or function pointer parameter list",
                        span,
                    );
                    return None;
                }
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
            let mut index = if !policy && tuple::is_tuple(config, &base, symbols) {
                if args.is_empty() {
                    return Some(tuple::empty(symbols));
                }
                tuple::template(symbols, args.len())
            } else {
                match generic_unit(config, &path, symbols) {
                    Some(index) => index,
                    None => {
                        config.submit_error(
                            CompileError::Resolve(ResolveError::UnknownGeneric),
                            span,
                        );
                        return None;
                    }
                }
            };

            let owner = &symbols.get_generic_unit(index).name;
            if let Some(implementation) = crate::ast::specialization::select(
                config,
                symbols,
                index.file_id(),
                owner.rsplit("::").next().unwrap(),
                &mut args,
                span,
            )
            .ok()?
            {
                let file = symbols.table(implementation.file);
                if args.is_empty() {
                    if let Some(id) = file.types.get_by_name(&implementation.full) {
                        return Some(id);
                    }
                }
                index = file
                    .generics
                    .units
                    .get_by_name(&implementation.full)
                    .or_else(|| {
                        crate::ast::const_generic::invalid(
                            config,
                            "Specialized Unit is unavailable",
                            span,
                        );
                        None
                    })?;
            }
            let mut unit = symbols.get_generic_unit(index).clone();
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
            let const_args = pack::split_constants(
                config,
                &mut args,
                unit.const_generics.len(),
                &unit.generics,
                &unit.generic_map,
                symbols,
                span,
            )?;
            let mut resolved = pack::resolve_list(config, args, symbols, Some(bindings))?;
            let variadic = pack::trailing(&unit.generics, &unit.generic_map, symbols);
            let pending = !policy
                && (pack::unresolved(&resolved, symbols)
                    || (variadic && resolved.iter().any(|ty| ty.is_generic(symbols))));
            if pending && const_args.is_empty() {
                return Some(crate::ast::types::UnitType::pending_application(
                    index,
                    resolved,
                    Default::default(),
                    symbols,
                ));
            }
            if unit.is_tuple() && resolved.len() != unit.generics.len() {
                if resolved.is_empty() {
                    return Some(tuple::empty(symbols));
                }
                index = tuple::template(symbols, resolved.len());
                unit = symbols.get_generic_unit(index).clone();
            }
            let pending_args = pending.then(|| resolved.clone());
            if !pending {
                resolved = pack::bind(
                    config,
                    resolved,
                    unit.generics.len(),
                    variadic,
                    span,
                    symbols,
                )?;
            }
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
                .filter_map(|(name, id)| Some((name.clone(), *params.get(id)?)))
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
            if let Some(args) = pending_args {
                return Some(crate::ast::types::UnitType::pending_application(
                    index, args, constants, symbols,
                ));
            }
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
