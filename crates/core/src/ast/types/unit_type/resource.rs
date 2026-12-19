use crate::ast::{
    Config, FuncIndex, TypeIndex,
    symbols::{PathSymbol, Resolution},
    types::CompileType,
};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::{Span, TempResource, TempType};
use std::{
    collections::HashSet,
    sync::{Arc, OnceLock},
};

/// Qualified copies of one concrete policy share its resolved release function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    pub declaration: TempResource,
    release: Arc<OnceLock<FuncIndex>>,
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
    pub fn bound_release(&self) -> Option<FuncIndex> {
        self.release.get().copied()
    }

    pub fn release(&self) -> FuncIndex {
        self.bound_release().expect("unbound resource policy")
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
            let CompileType::Unit(unit) = ty.unqualified(symbols) else {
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
    let CompileType::Unit(unit) = symbols.get_type(id).unqualified(symbols) else {
        unreachable!()
    };
    let policy = unit.resource.clone().unwrap();
    if policy.release.get().is_some() {
        return;
    }
    let decl = &policy.declaration;
    let base = unit.members[0].member_type;
    match (decl.null.0, symbols.get_type(base).unqualified(symbols)) {
        (Some(n), _) if base.is_integer(symbols) => {
            if !crate::constant_eval::check_integer_range(n, base, config, symbols, decl.null.1) {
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
    assert_eq!(
        *policy.release.get_or_init(|| index),
        index,
        "inconsistent release binding"
    );
}

/// Concrete release operations shared by dependency analysis and lowering.
/// Members already follow the destruction order chosen by Core.
pub enum DropAction<'a> {
    Release(&'a Policy),
    Fields(&'a [super::DropMember]),
    Variant(&'a [super::DropMember]),
}

impl super::UnitType {
    pub fn drop_action(&self) -> Option<DropAction<'_>> {
        if let Some(policy) = &self.resource {
            return Some(DropAction::Release(policy));
        }
        let fields = &self.deconstruct.as_ref()?.members;
        Some(if self.variant.is_some() {
            DropAction::Variant(fields)
        } else {
            DropAction::Fields(fields)
        })
    }
}

// Resource cleanup is implicit in EIR. A local, parameter or overwritten
// destination may invoke the release function even without an explicit call.
pub fn releases(
    body: &crate::ast::linear::LinearBody,
    symbols: &(impl crate::ast::types::TypeLookup + ?Sized),
) -> HashSet<FuncIndex> {
    let mut types = body.parameters().iter().map(|p| p.ty).collect::<Vec<_>>();
    use crate::ast::linear::Stmt;
    crate::ast::linear::visitor::visit_statements(body.statements(), &mut |stmt| match stmt {
        Stmt::ValueBlock { binding, .. } | Stmt::Declare { binding, .. } => types.push(binding.ty),
        Stmt::Assign { target_type, .. } => types.push(*target_type),
        Stmt::VariantMatch { branches, .. } => {
            types.extend(branches.iter().map(|(_, binding, _)| binding.ty))
        }
        _ => {}
    });
    let mut seen = HashSet::new();
    let mut found = HashSet::new();
    while let Some(ty) = types.pop() {
        if !ty.has_res(symbols) || !seen.insert(ty) {
            continue;
        }
        match symbols.get_type(ty).unqualified(symbols) {
            CompileType::List(list) => types.push(list.element_type),
            CompileType::Ref(r) if r.ownership => types.push(r.base),
            CompileType::Unit(unit) => match unit.drop_action() {
                Some(DropAction::Release(policy)) => found.extend(policy.bound_release()),
                Some(DropAction::Fields(fields) | DropAction::Variant(fields)) => {
                    types.extend(fields.iter().map(|field| field.ty))
                }
                None => {}
            },
            _ => {}
        }
    }
    found
}
