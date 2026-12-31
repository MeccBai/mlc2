//! Callable projections are resolved from signatures, never by compiling a body.
use super::{CompileType, TypeContext, pack};
use crate::ast::ops::*;
use crate::ast::symbols::StatementView;
use crate::ast::symbols::SymbolLookup;
use crate::ast::{
    Config, GenericIndex, TypeIndex, builtins::Builtin, const_generic::invalid,
    function::InstantiationActives, generic::GenericParameter, symbol_name::SymbolName,
    symbols::Resolution,
};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::{Span, Spanned, TempType};
use std::collections::HashMap;

pub use mlc_core::generic::Projection;

pub fn associated_type(
    owner: TypeIndex,
    name: &str,
    s: &dyn SymbolLookup,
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

pub fn project(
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
        types,
        allow_void: false,
    }
    .resolve(c, s, span, None, None, false)
}

pub fn query(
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
                associated: None,
                args: inputs,
                types,
                allow_void,
            }
            .resolve(
                config,
                s,
                raw.1,
                ctx.and_then(|ctx| ctx.statement_context()),
                None,
                false,
            )
        }),
    )
}
pub fn returns(
    config: &mut Config,
    raw: Spanned<TempType>,
    s: &mut dyn Resolution,
    ctx: &dyn TypeContext,
) -> Option<TypeIndex> {
    query(config, &raw, s, Some(ctx), false, true)
        .unwrap_or_else(|| super::resolve_type_with_bindings(config, raw, s, ctx))
        .filter(|t| !t.is_empty())
}

pub trait ResolveProjection: Sized {
    fn instantiate(
        self,
        c: &mut Config,
        map: &HashMap<GenericIndex, TypeIndex>,
        s: &mut dyn Resolution,
        span: Span,
    ) -> Option<TypeIndex>;
    fn instantiate_for(
        self,
        c: &mut Config,
        map: &HashMap<GenericIndex, TypeIndex>,
        s: &mut dyn Resolution,
        span: Span,
        checking: Option<GenericIndex>,
    ) -> Option<TypeIndex>;
    fn resolve(
        self,
        c: &mut Config,
        s: &mut dyn Resolution,
        span: Span,
        ctx: Option<&dyn StatementView>,
        via: Option<GenericIndex>,
        symbolic: bool,
    ) -> Option<TypeIndex>;
}
impl ResolveProjection for Projection {
    fn instantiate(
        self,
        c: &mut Config,
        map: &HashMap<GenericIndex, TypeIndex>,
        s: &mut dyn Resolution,
        span: Span,
    ) -> Option<TypeIndex> {
        self.instantiate_for(c, map, s, span, None)
    }

    fn instantiate_for(
        mut self,
        c: &mut Config,
        map: &HashMap<GenericIndex, TypeIndex>,
        s: &mut dyn Resolution,
        span: Span,
        checking: Option<GenericIndex>,
    ) -> Option<TypeIndex> {
        // Capture the parameter identity before replacing it. The method
        // itself still has to be public and visible to the template.
        let via = self
            .callable_owner()
            .filter(|t| !t.is_empty())
            .and_then(|t| {
                let CompileType::Generic(id) = s.get_type(t).unqualified(s) else {
                    return None;
                };
                let bound = s.get_generic(*id).bound.as_ref()?;
                let summary = crate::ast::constraints::declaration(bound.id, s)
                    .summary
                    .as_ref()?;
                summary
                    .invocation("", Some(&mlc_syntax::operators::Operator::Call))
                    .map(|_| *id)
            });
        for t in &mut self.types {
            *t = t.instantiation(c, map, s, None, span)?;
        }
        self.types = pack::expand(self.types, s);
        self.resolve(c, s, span, None, via, via.is_some() && via == checking)
    }
    fn resolve(
        self,
        c: &mut Config,
        s: &mut dyn Resolution,
        span: Span,
        ctx: Option<&dyn StatementView>,
        via: Option<GenericIndex>,
        symbolic: bool,
    ) -> Option<TypeIndex> {
        if self.types.iter().any(|t| t.is_generic(s)) {
            let key = format!("$projection:{self:?}");
            let mut parameter = GenericParameter::empty(key.clone());
            parameter.type_pack = self.args;
            parameter.projection = Some(self);
            let id = s.edit_symbols().insert_parameter_instance(key, parameter);
            return Some(s.insert_type(SymbolName::generic_type(id), CompileType::Generic(id)));
        }
        if let Some(name) = self.associated {
            let mut results = Vec::new();
            for owner in self.types {
                if name == "Types"
                    && let CompileType::Unit(unit) = s.get_type(owner).unqualified(s)
                    && unit.is_tuple()
                {
                    let fields = unit
                        .members
                        .iter()
                        .map(|m| m.member_type)
                        .collect::<Vec<_>>();
                    results.push(pack::intern(fields, s));
                    continue;
                }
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
            if (self.args && !extra.is_empty()) || f.variadic {
                invalid(
                    c,
                    "Expected a fixed function signature without extra type arguments",
                    span,
                );
                return None;
            }
            (f.params.clone(), f.returns)
        } else {
            let Some((index, generic)) = call_target(owner, s) else {
                invalid(
                    c,
                    "Expected a function pointer or a unique Call operator",
                    span,
                );
                return None;
            };
            let method = s.get_interface(index, generic).clone();
            if !crate::ast::symbols::resolver::interface_accessible(c, s, index, generic, false)
                && !crate::ast::symbols::resolver::guaranteed(ctx, s, owner, index, generic)
                && !via.is_some_and(|id| {
                    method.public && (method.exported || index.file_id() == id.file_id())
                })
            {
                invalid(c, "Call operator is not accessible", span);
                return None;
            }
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
            if !self.args {
                if !method.const_generics.is_empty()
                    || (extra.is_empty()
                        && !method.explicit_params().is_empty()
                        && !method
                            .explicit_params()
                            .last()
                            .is_some_and(|p| pack::parameter(p.0, s).is_some()))
                {
                    invalid(
                        c,
                        "Call requires a unique signature matching the argument types",
                        span,
                    );
                    return None;
                }
                map = crate::infer::call_bindings(
                    c,
                    method.explicit_params(),
                    false,
                    &method.generics,
                    &method.generic_map,
                    map,
                    HashMap::new(),
                    extra.iter().copied(),
                    span,
                    s,
                )
                .ok()?;
            }
            // Only args_of takes explicit method type parameters. A call binds the Args tail.
            let required = method
                .generics
                .iter()
                .filter(|n| !self.args || !symbolic || !n.starts_with("$args:"));
            let explicit = if self.args { extra } else { &[] };
            let names = required
                .clone()
                .filter(|n| !map.contains_key(&method.generic_map[*n]))
                .cloned()
                .collect::<Vec<_>>();
            if !method.const_generics.is_empty()
                || names.iter().any(|n| n.starts_with("$args:"))
                || explicit.len() != names.len() && !pack::trailing(&names, &method.generic_map, s)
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
                explicit.to_vec(),
                names.len(),
                pack::trailing(&names, &method.generic_map, s),
                span,
                s,
            )?;
            map.extend(names.iter().map(|n| method.generic_map[n]).zip(values));
            let active = InstantiationActives::default();
            for name in required {
                let id = method.generic_map[name];
                if !crate::ast::constraints::validate(c, s, id, map[&id], &map, span) {
                    return None;
                }
            }
            // A self-referential Call bound may forward the method's symbolic
            // Args slot. Only a real call binds it to concrete arguments.
            // A standalone args_of still requires a fixed signature.
            let symbolic_tail = if self.args && symbolic {
                method.explicit_params().last().map(|p| p.0).filter(|&ty| {
                    pack::parameter(ty, s).is_some_and(|id| {
                        method
                            .generics
                            .iter()
                            .any(|n| n.starts_with("$args:") && method.generic_map[n] == id)
                    })
                })
            } else {
                None
            };
            let mut subst = |ty: TypeIndex| {
                if Some(ty) == symbolic_tail {
                    return Some(ty);
                }
                if ty.is_generic(s) {
                    ty.instantiation(c, &map, s, Some(&active), span)
                } else {
                    Some(ty)
                }
            };
            let params = {
                method
                    .explicit_params()
                    .iter()
                    .map(|p| subst(p.0))
                    .collect::<Option<Vec<_>>>()?
            };
            let ret = match method.ret_type {
                Some(t) => Some(subst(t)?).filter(|t| !t.is_empty()),
                None => None,
            };
            (params, ret)
        };
        let params = pack::expand(params, s);
        if !self.args {
            if params.len() != extra.len() {
                c.submit_error(
                    CompileError::IllegalUse(IllegalUseError::CallableArity {
                        expected: params.len(),
                        found: extra.len(),
                    }),
                    span,
                );
                return None;
            }
            for (i, (&target, &actual)) in params.iter().zip(extra).enumerate() {
                if !crate::infer::numeric::accepts_argument(actual, target, false, s) {
                    c.submit_error(
                        CompileError::IllegalUse(IllegalUseError::CallableArgument {
                            position: i + 1,
                            expected: target.format(s),
                            found: actual.format(s),
                        }),
                        span,
                    );
                    return None;
                }
            }
        }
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

pub fn call_target(
    ty: TypeIndex,
    symbols: &dyn SymbolLookup,
) -> Option<(crate::ast::arena::InterfaceIndex, bool)> {
    operator_target(ty, mlc_syntax::operators::Operator::Call, symbols)
}

/// Signature queries can use an overload only when its identity is unambiguous.
pub fn operator_target(
    ty: TypeIndex,
    op: mlc_syntax::operators::Operator,
    symbols: &dyn SymbolLookup,
) -> Option<(crate::ast::arena::InterfaceIndex, bool)> {
    let (file, owner) = crate::ast::attribute::validate::unit_origin(ty, symbols)?;
    let [target] = symbols
        .symbols_in(file)
        .operators()
        .get(&(owner.to_owned(), op))?
        .as_slice()
    else {
        return None;
    };
    Some(*target)
}
