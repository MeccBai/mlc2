//! Callable projections are resolved from signatures, never by compiling a body.
use super::{CompileType, TypeContext, pack};
use crate::ast::{
    Config, GenericIndex, TypeIndex, builtins::Builtin, const_generic::invalid,
    function::InstantiationActives, generic::GenericRequire, symbol_name::SymbolName,
    symbols::Resolution,
};
use crate::parser::out::{Span, Spanned, TempType};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Projection {
    associated: Option<String>,
    args: bool,
    bound: bool,
    types: Vec<TypeIndex>,
    allow_void: bool,
}

pub(crate) fn associated_type(
    owner: TypeIndex,
    name: &str,
    s: &dyn Resolution,
    local: Option<crate::ast::config::FileId>,
) -> Option<TypeIndex> {
    let CompileType::Unit(u) = s.get_type(owner).unqualified(s) else {
        return None;
    };
    let file = u
        .application
        .as_ref()
        .map_or(owner.unqualified_index(s).file_id(), |app| {
            app.template.file_id()
        });
    u.aliases
        .iter()
        .find(|a| a.name == name && (a.public || Some(file) == local))
        .map(|a| a.member_type)
}

pub(crate) fn project(
    owner: TypeIndex,
    name: String,
    c: &mut Config,
    s: &mut dyn Resolution,
    span: Span,
) -> Option<TypeIndex> {
    let args = pack::parameter(owner, s).is_some()
        || matches!(s.get_type(owner), CompileType::TypePack(_));
    let types = pack::expand(vec![owner], s);
    Projection {
        associated: Some(name),
        args,
        bound: false,
        types,
        allow_void: false,
    }
    .resolve(c, s, span)
}

pub(crate) fn query(
    config: &mut Config,
    raw: &Spanned<TempType>,
    s: &mut dyn Resolution,
    ctx: Option<&dyn TypeContext>,
    list: bool,
    allow_void: bool,
) -> Option<Option<TypeIndex>> {
    let TempType::Generic { base, args } = &raw.0 else {
        return None;
    };
    let inputs = match crate::ast::dispatch::builtin(config, base, s)? {
        Builtin::ArgsOf => true,
        Builtin::ReturnOf => false,
        _ => return None,
    };
    if inputs && !list {
        invalid(
            config,
            "args_of requires a type argument or parameter list",
            raw.1,
        );
        return Some(None);
    }
    Some(
        pack::resolve_list(config, args.clone(), s, ctx).and_then(|types| {
            Projection {
                associated:None, args: inputs,
                bound:types.first().is_some_and(|t|matches!(s.get_type(*t).unqualified(s),CompileType::Generic(id) if s.get_generic(*id).requires.iter().any(is_call_bound))),
                types,
                allow_void,
            }
            .resolve(config, s, raw.1)
        }),
    )
}
pub(crate) fn returns(
    config: &mut Config,
    raw: Spanned<TempType>,
    s: &mut dyn Resolution,
    ctx: &dyn TypeContext,
) -> Option<TypeIndex> {
    query(config, &raw, s, Some(ctx), false, true)
        .unwrap_or_else(|| super::resolve_type_with_bindings(config, raw, s, ctx))
        .filter(|t| !t.is_empty())
}

impl Projection {
    pub(crate) fn instantiate(
        mut self,
        c: &mut Config,
        map: &HashMap<GenericIndex, TypeIndex>,
        s: &mut dyn Resolution,
        span: Span,
    ) -> Option<TypeIndex> {
        for t in &mut self.types {
            *t = t.instantiation(c, map, s, None, span)?;
        }
        self.types = pack::expand(self.types, s);
        self.resolve(c, s, span)
    }
    fn resolve(self, c: &mut Config, s: &mut dyn Resolution, span: Span) -> Option<TypeIndex> {
        if self.types.iter().any(|t| t.is_generic(s)) {
            let key = format!("$projection:{self:?}");
            let mut req = GenericRequire::empty(key.clone());
            req.type_pack = self.args;
            req.projection = Some(self);
            let id = s.local_mut().generics.requires.insert_instance(key, req);
            return Some(
                s.local_mut()
                    .types
                    .insert(SymbolName::generic_type(id), CompileType::Generic(id)),
            );
        }
        if let Some(name) = self.associated {
            let mut results = Vec::new();
            for owner in self.types {
                let Some(item) = associated_type(owner, &name, s, Some(c.file_id())) else {
                    invalid(
                        c,
                        &format!(
                            "Unknown or private associated type `{}::{name}`",
                            owner.format(s)
                        ),
                        span,
                    );
                    return None;
                };
                results.push(item);
            }
            return if self.args {
                Some(pack::intern(results, s))
            } else {
                results.into_iter().next()
            };
        }
        let Some((&owner, extra)) = self.types.split_first() else {
            invalid(c, "Expected a callable type", span);
            return None;
        };
        let (params, ret) = if let CompileType::Function(f) = s.get_type(owner).unqualified(s) {
            if !extra.is_empty() || f.variadic {
                invalid(
                    c,
                    "Expected a fixed function signature without extra type arguments",
                    span,
                );
                return None;
            }
            (f.params.clone(), f.returns)
        } else {
            let Some((index, generic)) = crate::ast::linear::build::call_target(owner, s) else {
                invalid(
                    c,
                    "Expected a function pointer or a unique Call operator",
                    span,
                );
                return None;
            };
            if !crate::ast::symbols::resolver::interface_accessible(c, s, index, generic, false)
                && !(self.bound
                    && s.get_interface(index, generic).public
                    && s.get_interface(index, generic).exported)
            {
                invalid(c, "Call operator is not accessible", span);
                return None;
            }
            let method = s.get_interface(index, generic).clone();
            let mut map = HashMap::new();
            if generic
                && crate::infer::generics::infer(
                    method.owner,
                    owner,
                    &mut map,
                    &method.generic_map,
                    s,
                )
                .is_err()
            {
                invalid(c, "Cannot bind Call receiver type", span);
                return None;
            }
            // The synthetic Args pack describes call-site values only.
            // It cannot occur in a declared return type.
            let required = method
                .generics
                .iter()
                .filter(|n| self.args || !n.starts_with("$args:"));
            let names = required
                .clone()
                .filter(|n| !map.contains_key(&method.generic_map[*n]))
                .cloned()
                .collect::<Vec<_>>();
            if !method.const_generics.is_empty()
                || names.iter().any(|n| n.starts_with("$args:"))
                || extra.len() != names.len() && !pack::trailing(&names, &method.generic_map, s)
            {
                invalid(
                    c,
                    "Call requires a unique signature with all method type arguments supplied",
                    span,
                );
                return None;
            }
            let values = pack::bind(
                c,
                extra.to_vec(),
                names.len(),
                pack::trailing(&names, &method.generic_map, s),
                span,
                s,
            )?;
            map.extend(names.iter().map(|n| method.generic_map[n]).zip(values));
            let active = InstantiationActives::default();
            for name in required {
                let id = method.generic_map[name];
                if !id.check_bound(map[&id], &map, c, s, &active, span) {
                    return None;
                }
            }
            let mut subst = |ty: TypeIndex| {
                if ty.is_generic(s) {
                    ty.instantiation(c, &map, s, Some(&active), span)
                } else {
                    Some(ty)
                }
            };
            let params = if self.args {
                method
                    .params
                    .iter()
                    .map(|p| subst(p.0))
                    .collect::<Option<Vec<_>>>()?
            } else {
                Vec::new()
            };
            let ret = match method.ret_type {
                Some(t) => Some(subst(t)?).filter(|t| !t.is_empty()),
                None => None,
            };
            (params, ret)
        };
        if self.args {
            Some(pack::intern(params, s))
        } else if ret.is_none() && !self.allow_void {
            invalid(c, "void is only valid in a return position", span);
            None
        } else {
            Some(ret.unwrap_or_else(TypeIndex::empty))
        }
    }
}
pub(crate) fn is_call_bound(requirement: &crate::ast::generic::Constraints) -> bool {
    use crate::ast::generic::{Constraints, GenericTypeRequire};
    matches!(
        requirement,
        Constraints::Type(GenericTypeRequire::Operator(op)) if op.is_call()
    )
}
