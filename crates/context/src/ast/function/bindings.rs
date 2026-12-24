use crate::ast::symbols::SymbolLookup;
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
    generic::GenericParameter,
    linear::VariableId,
    statement::Binding,
    symbol_name::SymbolName,
    symbols::StatementContext,
    types::{CompileType, resolve_type_with_bindings},
};
use crate::diagnostic::error::{CompileError, IllegalUseError, ResolveError};
use crate::parser::out::{ParamBinding, Span, Spanned, TempGenericParam, TempParam, TempType};

pub fn generics(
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
            .edit_symbols()
            .insert_parameter(identity.clone(), GenericParameter::empty(identity));
        let ty = symbols.insert_type(SymbolName::generic_type(index), CompileType::Generic(index));
        types.insert(parameter.name.clone(), ty);
        indices.insert(parameter.name.clone(), index);
        names.push(parameter.name.clone());
    }
    // Register packs first so earlier bounds may refer to the trailing pack.
    for parameter in &parameters {
        if config.is_poisoned() {
            break;
        }
        let Some((path, span)) = &parameter.constraint else {
            continue;
        };
        if !crate::ast::constraints::pack_subject(config, symbols, path) {
            continue;
        }
        if names.last() != Some(&parameter.name) || !parameter.constraint_args.is_empty() {
            super::super::const_generic::invalid(
                config,
                "std::meta::Types must be the final generic parameter and takes no arguments",
                *span,
            );
            break;
        }
        let id = indices[&parameter.name];
        let mut parameter = symbols.get_generic(id).clone();
        parameter.type_pack = true;
        symbols.edit_symbols().set_parameter(&id, parameter);
    }
    for parameter in &parameters {
        if config.is_poisoned() {
            break;
        }
        let id = indices[&parameter.name];
        let Some((path, _)) = &parameter.constraint else {
            continue;
        };
        if symbols.get_generic(id).type_pack
            && crate::ast::dispatch::builtin(config, path, symbols)
                == Some(crate::ast::builtins::Builtin::Types)
        {
            continue;
        }
        let Some(bound) = crate::ast::constraints::bind(config, symbols, parameter, &types) else {
            break;
        };
        let mut slot = symbols.get_generic(id).clone();
        slot.bound = Some(bound);
        symbols.edit_symbols().set_parameter(&id, slot);
    }
    (names, indices, types)
}

// A trailing Args introduces an inferred type pack, with no runtime wrapper.
pub fn args_parameter(
    c: &mut Config,
    params: &[TempParam],
    generics: &mut Vec<TempGenericParam>,
    s: &dyn SymbolLookup,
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
        receiver_slot: None,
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
        argument_owner: None,
    });
}

pub fn expand_args(
    params: &mut Vec<(TypeIndex, String)>,
    bindings: &mut Vec<(Span, ParamBinding)>,
    s: &dyn SymbolLookup,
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

pub fn signature(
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

pub fn source_parameters(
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

pub fn warn_mut_parameters(
    config: &mut Config,
    context: &dyn crate::ast::symbols::StatementView,
    parameters: &[VariableId],
    symbols: &dyn SymbolLookup,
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

pub fn context(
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
