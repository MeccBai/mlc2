use crate::ast::{
    arena,
    symbols::{self, Resolution},
    types,
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use crate::ast::{
    GenericIndex, TypeIndex,
    config::Config,
    generic::GenericRequire,
    linear::VariableId,
    statement::Binding,
    symbol_name::SymbolName,
    symbols::{StatementContext, SymbolTable},
    types::{CompileType, resolve_type_with_bindings},
};
use crate::diagnostic::error::{CompileError, IllegalUseError, ResolveError};
use crate::parser::out::{ParamBinding, Span, Spanned, TempGenericParam, TempParam, TempType};

pub(crate) fn generics(
    config: &mut Config,
    kind: &str,
    owner: &str,
    parameters: Vec<TempGenericParam>,
    symbols: &mut dyn Resolution,
) -> (
    Vec<String>,
    HashMap<String, GenericIndex>,
    HashMap<String, TypeIndex>,
) {
    let mut names = Vec::new();
    let mut indices = HashMap::new();
    let mut types = HashMap::new();
    for parameter in &parameters {
        if parameter.const_type.is_some() {
            super::super::const_generic::invalid(
                config,
                "Constant generic parameters are supported on functions and units",
                parameter.name_span,
            );
            break;
        }
        if indices.contains_key(&parameter.name) {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::DuplicateVariable {
                    name: parameter.name.clone(),
                }),
                parameter.name_span,
            );
            break;
        }
        let identity = SymbolName::generic_param(kind, owner, &parameter.name);
        let index = symbols
            .local_mut()
            .generics
            .requires
            .insert(identity.clone(), GenericRequire::empty(identity));
        let ty = symbols
            .local_mut()
            .types
            .insert(SymbolName::generic_type(index), CompileType::Generic(index));
        types.insert(parameter.name.clone(), ty);
        indices.insert(parameter.name.clone(), index);
        names.push(parameter.name.clone());
    }
    // Mark the pack before resolving constraints that forward it, even
    // when the constrained parameter precedes the pack declaration.
    for parameter in &parameters {
        if config.is_poisoned() {
            break;
        }
        if let Some((path, span)) = &parameter.constraint
            && crate::ast::dispatch::builtin(config, path, symbols)
                == Some(crate::ast::builtins::Builtin::Types)
        {
            if names.last() != Some(&parameter.name) || !parameter.constraint_args.is_empty() {
                super::super::const_generic::invalid(
                    config,
                    "std::meta::Types must be the final generic parameter and takes no arguments",
                    *span,
                );
                break;
            }
            let id = indices[&parameter.name];
            let mut req = symbols.get_generic(id).clone();
            req.type_pack = true;
            symbols.local_mut().generics.requires.set(&id, req);
        }
    }
    for parameter in parameters {
        if config.is_poisoned() {
            break;
        }
        let Some((path, span)) = parameter.constraint else {
            continue;
        };
        if symbols.get_generic(indices[&parameter.name]).type_pack {
            continue;
        }
        let Some(template) = GenericRequire::find(config, &path, symbols) else {
            config.submit_error(CompileError::Resolve(ResolveError::UnknownConstraint), span);
            break;
        };
        use crate::ast::types::pack;
        let Some(arguments) =
            pack::resolve_list(config, parameter.constraint_args, symbols, Some(&types))
        else {
            break;
        };
        let requirement = symbols.get_generic(template);
        let variadic = requirement
            .parameters
            .last()
            .is_some_and(|id| symbols.get_generic(*id).type_pack);
        if !pack::unresolved(&arguments, symbols)
            && (if variadic {
                arguments.len() + 1 < requirement.parameters.len()
            } else {
                requirement.parameters.len() != arguments.len()
            })
        {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::GenericCountMismatch),
                span,
            );
            break;
        }
        let index = indices[&parameter.name];
        let mut require = if requirement.parameters.is_empty() && arguments.is_empty() {
            requirement.clone()
        } else {
            let mut require = GenericRequire::empty(parameter.name);
            require.application = Some((template, arguments));
            require
        };
        require.name = symbols.get_generic(index).name.clone();
        require.exported = false;
        require.allow_reference = parameter.allow_reference;
        symbols.local_mut().generics.requires.set(&index, require);
    }
    (names, indices, types)
}

// A trailing Args introduces an inferred type pack, with no runtime wrapper.
pub(super) fn args_parameter(
    c: &mut Config,
    params: &[TempParam],
    generics: &mut Vec<TempGenericParam>,
    s: &dyn Resolution,
) {
    let Some(p) = params.last() else { return };
    let Some((TempType::Path(path), span)) = &p.ty else {
        return;
    };
    let path = path.segments.join("::");
    if s.using_target(c, &path).unwrap_or(path) != "std::meta::Args" {
        return;
    }
    if p.environment || p.binding == ParamBinding::Var {
        crate::ast::const_generic::invalid(c, "Args must be a trailing immutable parameter", *span);
        return;
    }
    generics.push(TempGenericParam {
        specialization: None,
        name: format!("$args:{}", p.name),
        name_span: p.name_span,
        const_type: None,
        constraint: Some((
            crate::parser::out::TempPath {
                segments: vec!["std".into(), "meta".into(), "Types".into()],
            },
            *span,
        )),
        constraint_args: vec![],
        allow_reference: false,
    });
}

pub(super) fn expand_args(
    params: &mut Vec<(TypeIndex, String)>,
    bindings: &mut Vec<(Span, ParamBinding)>,
    s: &dyn Resolution,
) {
    let Some((ty, name)) = params.last() else {
        return;
    };
    if ty.is_empty() {
        return;
    }
    let CompileType::TypePack(items) = s.get_type(*ty) else {
        return;
    };
    let name = name.clone();
    params.pop();
    let binding = bindings.pop();
    for (i, t) in items.iter().enumerate() {
        params.push((*t, format!("$args:{name}:{i}")));
        if let Some(b) = binding {
            bindings.push(b);
        }
    }
}

pub(super) fn signature(
    config: &mut Config,
    parameters: Vec<TempParam>,
    returns: Option<Spanned<TempType>>,
    types: &HashMap<String, TypeIndex>,
    symbols: &mut dyn Resolution,
) -> (Vec<(TypeIndex, String)>, Option<TypeIndex>) {
    let mut seen: HashSet<String> = types.keys().cloned().collect();
    let mut params = Vec::new();
    for parameter in parameters {
        if config.is_poisoned() {
            break;
        }
        if !seen.insert(parameter.name.clone()) {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::DuplicateVariable {
                    name: parameter.name,
                }),
                parameter.name_span,
            );
            break;
        }
        if let Some(&pack) = types.get(&format!("$args:{}", parameter.name)) {
            params.push((pack, parameter.name));
            continue;
        }
        let ty = match parameter.ty {
            Some(ty) => match resolve_type_with_bindings(config, ty, symbols, types) {
                Some(ty) => ty,
                None => break,
            },
            None if parameter.name == "..." => TypeIndex::empty(),
            None => {
                config.submit_error(
                    CompileError::Resolve(ResolveError::MissingType),
                    parameter.name_span,
                );
                break;
            }
        };
        params.push((ty, parameter.name));
    }
    let ret = returns
        .and_then(|ty| crate::ast::types::callable::returns(config, ty, symbols, types))
        .map(|ty| ty.with_immutability(false, symbols));
    (params, ret)
}

pub(super) fn source_parameters(
    parameters: &[(TypeIndex, String)],
    bindings: &[(Span, ParamBinding)],
    receiver: Option<(TypeIndex, Span)>,
    symbols: &mut dyn Resolution,
) -> Vec<VariableId> {
    receiver
        .into_iter()
        .map(|(ty, declaration)| VariableId {
            name: "self".into(),
            ty,
            declaration,
            constant: false,
        })
        .chain(
            parameters
                .iter()
                .enumerate()
                .filter_map(|(index, (ty, name))| {
                    if name == "..." {
                        return None;
                    }
                    let (declaration, binding) = bindings
                        .get(index)
                        .copied()
                        .unwrap_or_else(|| ((0..0).into(), ParamBinding::Macro));
                    Some(VariableId {
                        name: name.clone(),
                        ty: if binding == ParamBinding::Val {
                            ty.with_immutability(true, symbols)
                        } else {
                            *ty
                        },
                        declaration,
                        constant: false,
                    })
                }),
        )
        .collect()
}

pub(super) fn warn_mut_parameters(
    config: &mut Config,
    context: &StatementContext,
    parameters: &[VariableId],
    symbols: &dyn Resolution,
) {
    if config.is_poisoned() {
        return;
    }
    let bindings = match *context.belong() {
        symbols::EnumBool::False(index) => &symbols.get_function_regular(index).parameter_bindings,
        symbols::EnumBool::True(index) => &symbols.get_interface_regular(index).parameter_bindings,
    };
    let mut declared = bindings.iter();
    for parameter in parameters {
        let explicit_var =
            parameter.name != "self" && matches!(declared.next(), Some((_, ParamBinding::Var)));
        if parameter.declaration.start == parameter.declaration.end
            || parameter.name.starts_with('$')
        {
            continue;
        }
        if explicit_var
            && context
                .lookup(&parameter.name)
                .is_some_and(|b| b.usage.can_be_val())
        {
            config.submit_warning(
                crate::diagnostic::warning::Warning::UnnecessaryVarParameter {
                    name: parameter.name.clone(),
                },
                parameter.declaration,
            );
        }
        if let types::CompileType::Ref(reference) =
            symbols.get_type(parameter.ty).unqualified(symbols)
            && reference.mut_base
            && !reference.ownership
            && let Some(binding) = context.lookup(&parameter.name)
            && binding.usage.only_shared_reads()
        {
            config.submit_warning(
                crate::diagnostic::warning::Warning::PossiblyUnnecessaryMutParameter {
                    name: parameter.name.clone(),
                },
                parameter.declaration,
            );
        }
    }
}

pub(super) fn context(
    config: &mut Config,
    belong: symbols::EnumBool<arena::InterfaceIndex, arena::FuncIndex>,
    parameters: &[VariableId],
    generic_map: &HashMap<String, GenericIndex>,
    types: &HashMap<String, TypeIndex>,
    span: Span,
) -> StatementContext {
    let mut context = StatementContext::new(belong);
    for (name, index) in generic_map {
        if context.insert_generic_parameter(config, name.clone(), *index, span) {
            if let Some(ty) = types.get(name) {
                context.bind_generic_type(name, *ty);
            }
        }
    }
    for parameter in parameters {
        let binding = Arc::new(Binding {
            constant: Default::default(),
            usage: crate::ast::statement::BindingUsage::local(true),
            declaration_span: parameter.declaration,
            name: parameter.name.clone(),
            var_type: parameter.ty,
        });
        if parameter.name == "self" {
            context.insert_self(config, binding, parameter.declaration);
        } else {
            context.insert_parameter(config, binding, parameter.declaration);
        }
    }
    context
}
