//! Build structural evidence once per declaration. Resolution stays in the host.
use crate::{capability::*, constraints::Declaration, predicate};
use mlc_syntax::{
    operators::Operator,
    parser::out::{
        CapabilityExpr as Expr, ReceiverKind, Spanned, TempConstraints, TempGeneric,
        TempInterfaceSymbol, TempPath, TempType,
    },
};
use std::collections::{HashMap, HashSet};
pub trait Identity: Copy + Eq + std::hash::Hash + std::fmt::Debug {}
impl<T: Copy + Eq + std::hash::Hash + std::fmt::Debug> Identity for T {}
pub trait Environment<Id: Identity> {
    fn declaration(&self, id: Id) -> &Declaration<Id>;
    fn find(&self, path: &TempPath) -> Option<Id>;
    fn predicate(&self, path: &TempPath) -> Option<&'static str>;
    fn is_return_projection(&self, path: &TempPath) -> bool;

    fn in_scope(
        &mut self,
        id: Id,
        args: Vec<String>,
        active: &mut HashSet<Id>,
    ) -> Result<Proof<Id>, String>;
}
enum Target<Id> {
    Predicate(&'static str),
    Generic(Id),
}
fn lookup<Id: Identity>(
    s: &dyn Environment<Id>,
    path: &TempPath,
    arity: usize,
) -> Checked<Target<Id>> {
    if let Some(name) = s.predicate(path) {
        if predicate::arity(name) == arity {
            return Ok(Target::Predicate(name));
        }
    } else {
        let id = s
            .find(path)
            .ok_or_else(|| format!("unknown capability `{}`", path.segments.join("::")))?;
        if s.declaration(id).accepts_arity(arity) {
            return Ok(Target::Generic(id));
        }
    }
    Err(format!(
        "wrong number of arguments to `{}`",
        path.segments.join("::")
    ))
}
pub fn method_key(m: &TempInterfaceSymbol) -> String {
    match tag(m) {
        Ok(Some(op)) => format!("operator<{}>", operator_name(&op)),
        _ => m.name.clone(),
    }
}
pub fn path_type(t: &TempType) -> Option<(&TempPath, &[Spanned<TempType>])> {
    match t {
        TempType::Path(path) => Some((path, &[])),
        TempType::Generic { base, args } => Some((base, args)),
        _ => None,
    }
}
pub fn summary<Id: Identity>(s: &mut dyn Environment<Id>, id: Id) -> Checked<Summary<Id>> {
    let args = (0..s.declaration(id).syntax.parameters.len())
        .map(|n| format!("$arg{n}"))
        .collect();
    let proof = describe(s, id, args, &mut HashSet::new())?;
    Summary::from_proof(proof)
}
fn describe<Id: Identity>(
    s: &mut dyn Environment<Id>,
    id: Id,
    args: Vec<String>,
    active: &mut HashSet<Id>,
) -> Checked<Proof<Id>> {
    if !active.insert(id) {
        if args.first().is_some_and(|t| t.contains("::")) {
            return Ok(Proof::Atom(Fact::new(
                args[0].clone(),
                format!("recursive:{id:?}"),
                args.join(","),
            )));
        }
        return Err(format!(
            "cyclic capability `{}`",
            s.declaration(id).syntax.name
        ));
    }
    let result = s.in_scope(id, args, active);
    active.remove(&id);
    result
}
pub fn bind<Id: Identity>(
    s: &mut dyn Environment<Id>,
    id: Id,
    def: &TempGeneric,
    variadic: bool,
    args: Vec<String>,
    active: &mut HashSet<Id>,
) -> Checked<Proof<Id>> {
    let mut names = HashMap::new();
    for (i, p) in def.parameters.iter().enumerate() {
        let value = if i + 1 == def.parameters.len() && variadic {
            args[i..].join(",")
        } else {
            args[i].clone()
        };
        names.insert(p.name.clone(), value);
    }
    names.insert("Self".into(), names[&def.parameters[0].name].clone());
    let (expr, _) = def
        .expression
        .as_ref()
        .ok_or("missing capability expression")?;
    collect(expr, s, &names, &[], active, id)
}

type Names = HashMap<String, String>;
fn symbol<Id: Identity>(t: &TempType, names: &Names, s: &dyn Environment<Id>) -> String {
    let nested = |t| symbol(t, names, s);
    match t {
        TempType::Path(p) if !p.segments.is_empty() => {
            let mut path = p.segments.clone();
            if let Some(alias) = names.get(&path[0]) {
                path[0] = alias.clone()
            }
            path.join("::")
        }
        TempType::Projection(base, name) => format!("{}::{name}", nested(&base.0)),
        TempType::Reference { inner, mutable } => format!(
            "${}{}",
            if *mutable { "mut " } else { "" },
            nested(&inner.0)
        ),
        TempType::Resource { inner } => format!("res<{}>", nested(&inner.0)),
        TempType::Generic { base, args } if !args.is_empty() && s.is_return_projection(base) => {
            format!("{}::{CALL_RESULT}", nested(&args[0].0))
        }
        TempType::Generic { base, args } => format!(
            "{}<{}>",
            base.segments.join("::"),
            args.iter()
                .map(|a| nested(&a.0))
                .collect::<Vec<_>>()
                .join(",")
        ),
        TempType::Array { element, length } => format!("[{}:{length}]", nested(&element.0)),
        TempType::Associated(slot, inner) => format!("'{} {}", slot, nested(&inner.0)),
        _ => t.dump(),
    }
}

fn ensure_projection<Id: Identity>(
    t: &TempType,
    names: &Names,
    available: &[Fact<Id>],
) -> Checked<()> {
    match t {
        TempType::Path(p) if p.segments.len() > 1 && names.contains_key(&p.segments[0]) => {
            let owner = &names[&p.segments[0]];
            let alias = &p.segments[1];
            if !available
                .iter()
                .any(|f| f.target == *owner && f.key == format!("using {alias}"))
            {
                return Err(format!(
                    "declare `using {alias}` before projecting `{}`",
                    t.dump()
                ));
            }
        }
        TempType::Reference { inner, .. }
        | TempType::Associated(_, inner)
        | TempType::Resource { inner } => ensure_projection(&inner.0, names, available)?,
        TempType::Generic { args, .. } => {
            for arg in args {
                ensure_projection(&arg.0, names, available)?
            }
        }
        _ => (),
    }
    Ok(())
}

fn collect<Id: Identity>(
    expr: &Expr,
    s: &mut dyn Environment<Id>,
    names: &Names,
    available: &[Fact<Id>],
    active: &mut HashSet<Id>,
    declaration: Id,
) -> Checked<Proof<Id>> {
    Ok(match expr {
        Expr::MacroUnit { unit, .. } => {
            return Err(format!(
                "Unresolved macro unit requirement {}",
                unit.0.segments.join("::")
            ));
        }
        Expr::And(a, b) => {
            let lhs = collect(&a.0, s, names, available, active, declaration)?;
            let mut extended = available.to_vec();
            union(&mut extended, lhs.facts()?.0);
            Proof::All(vec![
                lhs,
                collect(&b.0, s, names, &extended, active, declaration)?,
            ])
        }
        Expr::Or(a, b) => Proof::Either(
            Box::new(collect(&a.0, s, names, available, active, declaration)?),
            Box::new(collect(&b.0, s, names, available, active, declaration)?),
        ),
        Expr::Call(path, args) => {
            for (t, _) in args {
                ensure_projection(t, names, available)?
            }
            let raw_args = args;
            let mut args = args
                .iter()
                .map(|(t, _)| symbol(t, names, s))
                .collect::<Vec<_>>();
            match lookup(s, path, args.len())? {
                Target::Generic(id) => {
                    let mut proof = describe(s, id, args, active)?;
                    proof.forward(declaration, raw_args);
                    proof
                }
                Target::Predicate(name) => {
                    Proof::Atom(Fact::new(args.remove(0), name, args.join(",")))
                }
            }
        }
        Expr::Equal(a, b) => {
            ensure_projection(&a.0, names, available)?;
            ensure_projection(&b.0, names, available)?;
            Proof::Atom(Fact::new(
                symbol(&a.0, names, s),
                "==",
                symbol(&b.0, names, s),
            ))
        }
        Expr::All {
            source,
            members,
            predicate,
        } => {
            ensure_projection(&source.0, names, available)?;
            let (path, args) = path_type(&predicate.0).ok_or("expected a capability for all")?;
            let id = match lookup(s, path, args.len() + 1)? {
                Target::Generic(id) => Some(id),
                Target::Predicate(_) => None,
            };
            let owner = symbol(&source.0, names, s);
            let requirement = Proof::Atom(Fact::new(
                owner.clone(),
                if *members { "all members" } else { "all" },
                format!("{id:?}:{}", symbol(&predicate.0, names, s)),
            ));
            // all(P, C) guarantees exactly the associated names common to every
            // branch of C on each element. Do not grant methods of an element
            // to the pack, or project constraints on members_of onto the owner.
            let Some(id) = id.filter(|_| !members) else {
                return Ok(requirement);
            };
            let element = format!("{owner}::#element");
            let inputs = std::iter::once(element.clone())
                .chain(args.iter().map(|(ty, _)| symbol(ty, names, s)))
                .collect();
            let (guaranteed, _) = describe(s, id, inputs, active)?.facts()?;
            let mut proofs = vec![requirement];
            for fact in guaranteed {
                // A pack is transferable precisely when every element is.
                if fact.target == element
                    && (fact.key.starts_with("using ") || fact.key == "send_able")
                {
                    proofs.push(Proof::Atom(Fact::new(owner.clone(), fact.key, "")));
                }
            }
            Proof::All(proofs)
        }
        Expr::Interface {
            target,
            parameters,
            requirements,
        } => {
            ensure_projection(&target.0, names, available)?;
            let owner = symbol(&target.0, names, s);
            let mut context = names.clone();
            context.insert("Self".into(), owner.clone());
            for (i, p) in parameters.iter().enumerate() {
                if context.contains_key(&p.name) {
                    return Err(format!("duplicate local type `{}`", p.name));
                }
                let bound = if let Some((path, _)) = &p.constraint {
                    lookup(s, path, p.constraint_args.len() + 1)?;
                    path.segments.join("::")
                } else {
                    String::new()
                };
                context.insert(p.name.clone(), format!("$local{i}:{bound}"));
            }
            let mut facts = Vec::new();
            let mut aliases = Vec::new();
            let mut scope = available.to_vec();
            for (rule, _) in requirements {
                let fact = match rule {
                    TempConstraints::Alias(_, rhs) => {
                        for path in crate::aliases::projections(&rhs.0) {
                            let Some(mut root) = context.get(&path.segments[0]).cloned() else {
                                continue;
                            };
                            for member in &path.segments[1..] {
                                let fact = Fact::new(root.clone(), format!("using {member}"), "");
                                scope.push(fact.clone());
                                facts.push(Proof::Atom(fact));
                                root = format!("{root}::{member}");
                            }
                        }
                        continue;
                    }
                    TempConstraints::Using(name) => {
                        context.insert(name.clone(), format!("{owner}::{name}"));
                        aliases.push(name.clone());
                        Fact::new(owner.clone(), format!("using {name}"), "")
                    }
                    TempConstraints::Interface(m) => {
                        let op = tag(m)?;
                        if !m.generics.is_empty() {
                            return Err("declare local type parameters on interface".into());
                        }
                        if let Some(op) = op
                            && op.is_call()
                            && !matches!(
                                (op, m.receiver),
                                (Operator::Call, ReceiverKind::Shared)
                                    | (Operator::CallMut, ReceiverKind::Exclusive)
                                    | (
                                        Operator::CallOnce,
                                        ReceiverKind::Value | ReceiverKind::MutableValue
                                    )
                            )
                        {
                            return Err("invalid Call requirement receiver".into());
                        }
                        let mut params = Vec::new();
                        for p in &m.params {
                            let ty = &p.ty.as_ref().ok_or("missing interface parameter type")?.0;
                            ensure_projection(ty, &context, &scope)?;
                            params.push(symbol(ty, &context, s));
                        }
                        if let Some((ty, _)) = &m.return_type {
                            ensure_projection(ty, &context, &scope)?
                        }
                        let result = m.return_type.as_ref().map(|t| symbol(&t.0, &context, s));
                        let mut fact = Fact::new(
                            owner.clone(),
                            method_key(m),
                            format!(
                                "{:?}{:?}({params:?})->{result:?}",
                                m.receiver_slot, m.writes
                            ),
                        );
                        let forwarding = context
                            .iter()
                            .filter_map(|(name, value)| {
                                Some((name.clone(), value.strip_prefix("$arg")?.parse().ok()?))
                            })
                            .collect();
                        fact.method = Some(std::sync::Arc::new(Method {
                            signature: m.clone(),
                            declaration,
                            forwarding,
                            aliases: aliases.clone(),
                            locals: parameters.clone(),
                            via: Vec::new(),
                        }));
                        fact
                    }
                    _ => return Err("invalid interface requirement".into()),
                };
                scope.push(fact.clone());
                facts.push(Proof::Atom(fact));
            }
            Proof::All(facts)
        }
    })
}
