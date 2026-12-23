//! Evaluate declarations under their own symbol scope. A failed alternative must
//! not poison the caller or authorize a call from another branch.
use super::{
    Config, GenericIndex, TypeIndex,
    arena::InterfaceIndex,
    constraints,
    contract::{Contract, Marks},
    symbols::Resolution,
    types::{CompileType, pack, resolve_type_with_bindings},
};
use crate::parser::out::{
    CapabilityExpr as Expr, Span, Spanned, TempConstraints, TempGeneric, TempGenericParam,
    TempInterfaceSymbol, TempPath, TempType,
};
use mlc_syntax::operators::Operator;
use std::collections::HashMap;

mod interface;
pub(crate) use interface::inference_signature;
mod predicate;
mod summary;
pub(crate) use summary::{Method, Summary, summary};

impl Method {
    pub(crate) fn accepts_call(&self, actual: &Self) -> bool {
        matches!((tag(&self.signature),tag(&actual.signature)), (Ok(Some(expected)),Ok(Some(given))) if interface::call_compatible(&expected,&given))
    }
}
#[cfg(test)]
mod tests;

type Checked<T> = Result<T, String>;
type Types = HashMap<String, TypeIndex>;
type Substitution = HashMap<GenericIndex, TypeIndex>;
type Methods = HashMap<(TypeIndex, String), (InterfaceIndex, Option<Substitution>)>;

pub(crate) fn scoped<T>(
    config: &Config,
    s: &mut dyn Resolution,
    id: GenericIndex,
    f: impl FnOnce(&mut Config, &mut dyn Resolution, &TempGeneric) -> Checked<T>,
) -> Checked<T> {
    let declaration = constraints::declaration(id, s).syntax.clone();
    let owner = id.file_id();
    if owner == s.local().types.file_id() {
        return f(&mut config.worker(), s, &declaration);
    }
    let mut c = s
        .file_config(owner)
        .ok_or("missing capability definition context")?
        .worker();
    let scope = s
        .select_file(owner)
        .ok_or("cannot enter capability definition")?;
    let result = f(&mut c, s, &declaration);
    s.restore_scope(scope);
    result
}

fn tag(m: &TempInterfaceSymbol) -> Checked<Option<Operator>> {
    let mut tag = None;
    for attr in &m.attributes {
        let Some(name) = attr
            .strip_prefix("operator(")
            .and_then(|n| n.strip_suffix(')'))
        else {
            return Err(format!(
                "unsupported interface requirement attribute `{attr}`"
            ));
        };
        if tag.is_some() {
            return Err("duplicate operator requirement".into());
        }
        tag = Some(
            super::attribute::operator_tag(name)
                .ok_or_else(|| format!("unknown operator `{name}`"))?,
        );
    }
    Ok(tag)
}
fn method_key(m: &TempInterfaceSymbol) -> String {
    match tag(m) {
        Ok(Some(op)) => format!("operator<{}>", super::attribute::operator_name(&op)),
        _ => m.name.clone(),
    }
}
fn path_type(t: &TempType) -> Option<(&TempPath, &[Spanned<TempType>])> {
    match t {
        TempType::Path(path) => Some((path, &[])),
        TempType::Generic { base, args } => Some((base, args)),
        _ => None,
    }
}
fn plain(t: &TempType) -> &TempType {
    match t {
        TempType::Associated(_, inner) => plain(&inner.0),
        _ => t,
    }
}
fn bare(t: &TempType) -> Option<&str> {
    if let TempType::Path(p) = plain(t)
        && let [name] = p.segments.as_slice()
    {
        Some(name)
    } else {
        None
    }
}

#[derive(Clone, Default)]
struct Env {
    consumer: Option<super::config::FileId>,
    types: Types,
    marks: HashMap<String, Vec<Marks>>,
}
impl Env {
    fn resolve(
        &self,
        c: &mut Config,
        s: &mut dyn Resolution,
        t: &Spanned<TempType>,
    ) -> Checked<TypeIndex> {
        if let Some(name) = bare(&t.0) {
            if name == "void" {
                return Ok(TypeIndex::empty());
            }
            if let Some(&ty) = self.types.get(name) {
                return Ok(ty);
            }
        }
        // Associated requirements always need a public declaration, including
        // when the owner happens to live in the capability's own module.
        if let TempType::Path(p) = plain(&t.0)
            && let [root, members @ ..] = p.segments.as_slice()
            && let Some(&owner) = self.types.get(root)
        {
            return members
                .iter()
                .try_fold(owner, |ty, member| associated(ty, member, s));
        }
        if let TempType::Projection(base, member) = plain(&t.0) {
            return associated(self.resolve(c, s, base)?, member, s);
        }
        let mut local = c.worker();
        resolve_type_with_bindings(&mut local, t.clone(), s, &self.types)
            .filter(|_| !local.is_poisoned())
            .ok_or_else(|| format!("cannot resolve type `{}`", t.0.dump()))
    }
    fn slots(&self, t: &TempType) -> Vec<Marks> {
        let explicit = t.slot_marks();
        if let Some(marks) = bare(t).and_then(|n| self.marks.get(n)) {
            if explicit.is_empty() {
                return marks.clone();
            }
            return vec![explicit; marks.len()];
        }
        vec![explicit]
    }
}
fn associated(owner: TypeIndex, name: &str, s: &dyn Resolution) -> Checked<TypeIndex> {
    if owner.is_empty() {
        return Err("void has no associated types".into());
    }
    super::types::callable::associated_type(owner, name, s, None).ok_or_else(|| {
        format!(
            "type `{}` requires public associated type `{name}`",
            owner.format(s)
        )
    })
}

pub(crate) fn prove(
    c: &mut Config,
    s: &mut dyn Resolution,
    id: GenericIndex,
    args: &[TypeIndex],
    span: Span,
) -> Checked<()> {
    prove_marked(c, s, id, args, span, c.file_id(), None, &[])
}

pub(crate) fn prove_marked(
    c: &mut Config,
    s: &mut dyn Resolution,
    id: GenericIndex,
    args: &[TypeIndex],
    span: Span,
    consumer: super::config::FileId,
    receiver_slot: Option<u32>,
    arguments: &[Spanned<TempType>],
) -> Checked<()> {
    let marks = std::iter::once(receiver_slot.into_iter().map(|slot| (0, slot)).collect())
        .chain(arguments.iter().map(|(t, _)| t.slot_marks()))
        .collect::<Vec<Marks>>();
    evaluate(c, s, id, args, &marks, span, consumer).map(|_| ())
}

pub(crate) fn prove_methods(
    c: &mut Config,
    s: &mut dyn Resolution,
    id: GenericIndex,
    args: &[TypeIndex],
    span: Span,
) -> Checked<Vec<InterfaceIndex>> {
    let summary = constraints::declaration(id, s)
        .summary
        .clone()
        .ok_or("missing capability summary")?;
    let methods = evaluate(c, s, id, args, &[], span, c.file_id())?;
    let owner = args
        .first()
        .ok_or("missing dispatch subject")?
        .unqualified_index(s);
    summary
        .methods()
        .map(|m| {
            let (index, bindings) = methods
                .get(&(owner, method_key(m)))
                .ok_or_else(|| format!("method `{}` has no addressable implementation", m.name))?;
            let target = match bindings {
                None => *index,
                Some(map) => index.instantiation(c, map, s, None, span),
            };
            if target.is_empty() || c.is_poisoned() {
                Err(format!("cannot instantiate method `{}`", m.name))
            } else {
                Ok(target)
            }
        })
        .collect()
}

// A type projection can re-enter the solver through ordinary generic binding.
// Track only this worker's synchronous proof stack, never other workers.
thread_local! {
    static ACTIVE:std::cell::RefCell<Vec<(GenericIndex,Vec<TypeIndex>)>>=const{std::cell::RefCell::new(Vec::new())};
}
struct Active;
impl Drop for Active {
    fn drop(&mut self) {
        ACTIVE.with_borrow_mut(|a| {
            a.pop();
        });
    }
}
fn evaluate(
    c: &Config,
    s: &mut dyn Resolution,
    id: GenericIndex,
    args: &[TypeIndex],
    marks: &[Marks],
    span: Span,
    consumer: super::config::FileId,
) -> Checked<Methods> {
    let _guard = ACTIVE.with_borrow_mut(|a| {
        if a.iter().any(|(i, t)| *i == id && t == args) {
            return Err("cyclic capability proof");
        }
        mlc_syntax::stack::instantiation(c.current_file());
        a.push((id, args.to_vec()));
        Ok(Active)
    })?;
    scoped(c, s, id, |c, s, def| {
        let Some((expr, _)) = &def.expression else {
            return Err("missing capability expression".into());
        };
        if args.is_empty() || def.parameters.len() != args.len() {
            return Err(format!("wrong number of type arguments to `{}`", def.name));
        }
        let mut env = Env {
            consumer: Some(consumer),
            ..Env::default()
        };
        for (i, (param, &ty)) in def.parameters.iter().zip(args).enumerate() {
            let is_pack = !ty.is_empty() && matches!(s.get_type(ty), CompileType::TypePack(_));
            if is_pack != (i + 1 == args.len() && constraints::declaration(id, s).variadic) {
                return Err(format!("wrong argument kind for `{}`", param.name));
            }
            env.types.insert(param.name.clone(), ty);
            let slots = if is_pack {
                marks.get(i..).unwrap_or_default().to_vec()
            } else {
                vec![marks.get(i).cloned().unwrap_or_default()]
            };
            env.marks.insert(param.name.clone(), slots);
        }
        env.types.insert("Self".into(), args[0]);
        env.marks
            .insert("Self".into(), env.marks[&def.parameters[0].name].clone());
        env.bounds(c, s, &def.parameters, span)?;
        env.eval(c, s, expr, span)
    })
}

impl Env {
    fn bounds(
        &self,
        c: &mut Config,
        s: &mut dyn Resolution,
        params: &[TempGenericParam],
        span: Span,
    ) -> Checked<()> {
        for p in params {
            if let Some((path, _)) = &p.constraint {
                let ty = *self
                    .types
                    .get(&p.name)
                    .ok_or_else(|| format!("cannot infer `{}`", p.name))?;
                if !ty.is_empty() && matches!(s.get_type(ty), CompileType::TypePack(_)) {
                    continue;
                }
                self.call(c, s, path, &p.constraint_args, Some(ty), span)?;
            }
        }
        Ok(())
    }
    fn call(
        &self,
        c: &mut Config,
        s: &mut dyn Resolution,
        path: &TempPath,
        raw: &[Spanned<TempType>],
        subject: Option<TypeIndex>,
        span: Span,
    ) -> Checked<Methods> {
        if let Some(name) = constraints::predicate(c, path, s) {
            predicate::test(self, c, s, name, subject, raw)?;
            return Ok(Methods::new());
        }
        let id = constraints::find(c, path, s)
            .ok_or_else(|| format!("unknown capability `{}`", path.segments.join("::")))?;
        let mut args = subject.into_iter().collect::<Vec<_>>();
        let mut marks = vec![vec![]; args.len()];
        for t in raw {
            let ty = self.resolve(c, s, t)?;
            args.push(ty);
            marks.extend(self.slots(&t.0));
        }
        let def = constraints::declaration(id, s);
        let args = pack::expand(args, s);
        let args = pack::bind(
            &mut c.worker(),
            args,
            def.syntax.parameters.len(),
            def.variadic,
            span,
            s,
        )
        .ok_or_else(|| {
            format!(
                "wrong number of arguments to `{}`",
                path.segments.join("::")
            )
        })?;
        evaluate(c, s, id, &args, &marks, span, self.consumer.unwrap())
    }
    fn eval(
        &mut self,
        c: &mut Config,
        s: &mut dyn Resolution,
        expr: &Expr,
        span: Span,
    ) -> Checked<Methods> {
        match expr {
            Expr::And(lhs, rhs) => {
                let mut methods = self.eval(c, s, &lhs.0, span)?;
                methods.extend(self.eval(c, s, &rhs.0, span)?);
                Ok(methods)
            }
            Expr::Or(lhs, rhs) => {
                let mut left = self.clone();
                let mut right = self.clone();
                match (
                    left.eval(c, s, &lhs.0, span),
                    right.eval(c, s, &rhs.0, span),
                ) {
                    (Err(a), Err(b)) => Err(format!("neither alternative matched ({a}) or ({b})")),
                    (Ok(m), Err(_)) => {
                        *self = left;
                        Ok(m)
                    }
                    (Err(_), Ok(m)) => {
                        *self = right;
                        Ok(m)
                    }
                    (Ok(mut a), Ok(b)) => {
                        for (k, t) in left.types {
                            if right.types.get(&k) == Some(&t) {
                                self.types.insert(k, t);
                            }
                        }
                        a.extend(b);
                        Ok(a)
                    }
                }
            }
            Expr::Equal(lhs, rhs) => {
                let a = self.resolve(c, s, lhs)?;
                let b = self.resolve(c, s, rhs)?;
                let same = if a.is_empty() || b.is_empty() {
                    a == b
                } else if let (CompileType::TypePack(x), CompileType::TypePack(y)) =
                    (s.get_type(a), s.get_type(b))
                {
                    x.len() == y.len() && x.iter().zip(y).all(|(i, j)| i.same_argument(*j, s))
                } else {
                    a.same_argument(b, s)
                };
                if !same {
                    return Err(format!("expected {} == {}", lhs.0.dump(), rhs.0.dump()));
                }
                Ok(Methods::new())
            }
            Expr::Call(path, args) => self.call(c, s, path, args, None, span),
            Expr::All {
                source,
                members,
                predicate,
            } => {
                let ty = self.resolve(c, s, source)?;
                if ty.is_empty() {
                    return Err("cannot enumerate void".into());
                }
                let items = match (members, s.get_type(ty).unqualified(s)) {
                    (true, CompileType::Unit(u)) => match &u.variant {
                        Some(v) => v.candidates.clone(),
                        None => u.members.iter().map(|m| m.member_type).collect(),
                    },
                    (false, CompileType::TypePack(items)) => items.clone(),
                    _ => return Err(format!("cannot enumerate `{}`", ty.format(s))),
                };
                let (path, args) =
                    path_type(&predicate.0).ok_or("expected a capability for all")?;
                for (index, item) in items.into_iter().enumerate() {
                    self.call(c, s, path, args, Some(item), span)
                        .map_err(|e| format!("element {index}: {e}"))?;
                }
                Ok(Methods::new())
            }
            Expr::Interface {
                target,
                parameters,
                requirements,
            } => self.interface(c, s, target, parameters, requirements, span),
        }
    }
}
