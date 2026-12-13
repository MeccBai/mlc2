use crate::ast::{
    Config, FuncIndex, TypeIndex,
    symbols::{PathSymbol, Resolution},
    types::CompileType,
};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::{Span, TempResource, TempType};
use std::{cell::OnceCell, rc::Rc};

/// Qualified copies of one concrete policy share its resolved release function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    pub declaration: TempResource,
    release: Rc<OnceCell<FuncIndex>>,
}

impl From<TempResource> for Policy {
    fn from(declaration: TempResource) -> Self {
        Self {
            declaration,
            release: Default::default(),
        }
    }
}

impl Policy {
    pub fn release(&self) -> FuncIndex {
        *self.release.get().expect("unbound resource policy")
    }
}

pub(crate) fn reject(config: &mut Config, span: Span, reason: impl Into<String>) {
    config.submit_error(
        CompileError::IllegalUse(IllegalUseError::InvalidResource {
            reason: reason.into(),
        }),
        span,
    );
}

// A policy can reference a release function declared later in the same module.
pub(crate) fn bind_declarations(config: &mut Config, symbols: &mut dyn Resolution) {
    let mut policies = symbols
        .local()
        .types
        .entries()
        .filter_map(|(_, id, ty)| {
            let CompileType::Unit(unit) = ty.unqualified() else {
                return None;
            };
            let policy = unit.resource.as_ref()?;
            (!unit.has_generic()).then_some((policy.declaration.release.1.start, id))
        })
        .collect::<Vec<_>>();
    policies.sort_by_key(|(start, _)| *start);
    for (_, id) in policies {
        bind(config, symbols, id);
        if config.is_poisoned() {
            break;
        }
    }
}

pub(super) fn bind(config: &mut Config, symbols: &mut dyn Resolution, id: TypeIndex) {
    let CompileType::Unit(unit) = symbols.get_type(id).unqualified() else {
        unreachable!()
    };
    let policy = unit.resource.clone().unwrap();
    if policy.release.get().is_some() {
        return;
    }
    let decl = &policy.declaration;
    let base = unit.members[0].member_type;
    match (decl.null.0, symbols.get_type(base).unqualified()) {
        (Some(n), _) if base.is_integer(symbols) => {
            if !crate::infer::constant_value::check_integer_range(
                n,
                base,
                config,
                symbols,
                decl.null.1,
            ) {
                return;
            }
        }
        (None | Some(0), CompileType::Ref(r)) if !r.ownership => {}
        _ => {
            return reject(
                config,
                decl.null.1,
                "expected an integer handle with an integer sentinel or a reference with a null sentinel",
            );
        }
    }
    let (path, span) = &decl.release;
    let Some(PathSymbol::Function { mut index, generic }) =
        symbols.resolve_path(config, path, None)
    else {
        return reject(
            config,
            *span,
            format!("unknown release function `{}`", path.segments.join("::")),
        );
    };
    if generic {
        let callee = symbols.get_function(index, true);
        let Some(app) = &unit.application else {
            return reject(config, *span, "generic release requires a generic policy");
        };
        let template = symbols.get_generic_unit(app.template);
        if callee.generics.len() != 1
            || !callee.const_generics.is_empty()
            || !matches!(decl.arguments.as_slice(), [(TempType::Path(p),_)] if p.segments == template.generics)
        {
            return reject(
                config,
                *span,
                "pass the resource type parameter to the generic release function",
            );
        }
        let bindings = [(callee.generic_map[&callee.generics[0]], app.arguments[0])].into();
        index = index.instantiation(config, &bindings, symbols, None, *span);
        if config.is_poisoned() {
            return;
        }
    } else if !decl.arguments.is_empty() {
        return reject(
            config,
            *span,
            "unexpected type arguments on release function",
        );
    }
    let function = symbols.get_function_regular(index);
    if function.builtin().is_some()
        || function.environment != 0
        || !matches!(function.params.as_slice(), [(ty,_)] if !ty.is_empty() && ty.type_check(false,&base,symbols))
        || function.ret_type.is_some_and(|ty| !ty.is_integer(symbols))
    {
        return reject(
            config,
            *span,
            format!(
                "release must accept exactly one {} and return void or an integer",
                base.format(symbols)
            ),
        );
    }
    policy.release.set(index).unwrap();
}
