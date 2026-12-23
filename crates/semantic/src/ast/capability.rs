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
use crate::ast::ops::*;
use crate::ast::symbols::SymbolLookup;
use crate::parser::out::{
    Span, Spanned, TempConstraints, TempGeneric, TempGenericParam, TempInterfaceSymbol, TempPath,
    TempType,
};
use mlc_syntax::operators::Operator;
use std::collections::HashMap;

mod interface;
pub(crate) use interface::inference_signature;
mod predicate;
mod summary;
pub(crate) use summary::{Method, Summary, summary};

#[cfg(test)]
mod tests;

type Checked<T> = Result<T, String>;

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
    if owner == s.current_symbols().file_id() {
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

use mlc_gir::capability::tag;
use mlc_gir::proof::{self, Bindings, plain};
use mlc_gir::solver::method_key;
type Env = Bindings<TypeIndex>;
fn resolve(
    env: &Env,
    c: &mut Config,
    s: &mut dyn Resolution,
    t: &Spanned<TempType>,
) -> Checked<TypeIndex> {
    env.resolve(
        s,
        t,
        TypeIndex::empty(),
        |s, owner, name| associated(owner, name, s),
        |s, t| {
            let mut local = c.worker();
            resolve_type_with_bindings(&mut local, t.clone(), s, &env.types)
                .filter(|_| !local.is_poisoned())
                .ok_or_else(|| format!("cannot resolve type `{}`", t.0.dump()))
        },
    )
}
fn associated(owner: TypeIndex, name: &str, s: &dyn SymbolLookup) -> Checked<TypeIndex> {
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
    let marks = proof::argument_marks(receiver_slot, arguments);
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
                Some(map) => {
                    s.instantiate_interface(*index, c, map, Default::default(), None, span)
                }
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
fn evaluate(
    c: &Config,
    s: &mut dyn Resolution,
    id: GenericIndex,
    args: &[TypeIndex],
    marks: &[Marks],
    span: Span,
    consumer: super::config::FileId,
) -> Checked<Methods> {
    proof::enter(&ACTIVE, id, args, || {
        mlc_syntax::stack::instantiation(c.current_file());
        scoped(c, s, id, |c, s, def| {
            let variadic = constraints::declaration(id, s).variadic;
            mlc_gir::evaluate::prove(
                &mut ProofHost { c, s, span },
                def,
                variadic,
                args,
                marks,
                consumer,
            )
        })
    })
}
fn call(
    env: &Env,
    c: &mut Config,
    s: &mut dyn Resolution,
    path: &TempPath,
    raw: &[Spanned<TempType>],
    subject: Option<TypeIndex>,
    span: Span,
) -> Checked<Methods> {
    if let Some(name) = constraints::predicate(c, path, s) {
        predicate::test(env, c, s, name, subject, raw)?;
        return Ok(Methods::new());
    }
    let id = constraints::find(c, path, s)
        .ok_or_else(|| format!("unknown capability `{}`", path.segments.join("::")))?;
    let (args, marks) = env.arguments(subject, raw, |t| resolve(env, c, s, t))?;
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
    evaluate(c, s, id, &args, &marks, span, env.consumer.unwrap())
}
struct ProofHost<'a> {
    c: &'a mut Config,
    s: &'a mut dyn Resolution,
    span: Span,
}
impl mlc_gir::evaluate::Host for ProofHost<'_> {
    type Item = TypeIndex;
    type Key = (TypeIndex, String);
    type Method = (InterfaceIndex, Option<Substitution>);
    fn is_pack(&self, ty: TypeIndex) -> bool {
        !ty.is_empty() && matches!(self.s.get_type(ty), CompileType::TypePack(_))
    }
    fn equal(
        &mut self,
        env: &Env,
        lhs: &Spanned<TempType>,
        rhs: &Spanned<TempType>,
    ) -> Checked<bool> {
        let (c, s) = (&mut *self.c, &mut *self.s);
        let a = resolve(env, c, s, lhs)?;
        let b = resolve(env, c, s, rhs)?;
        Ok(proof::same::<super::types::CompilerTypes>(
            a,
            b,
            s,
            |i, j| i.same_argument(j, s),
        ))
    }
    fn items(
        &mut self,
        env: &Env,
        source: &Spanned<TempType>,
        members: bool,
    ) -> Checked<Vec<TypeIndex>> {
        let (c, s) = (&mut *self.c, &mut *self.s);
        let ty = resolve(env, c, s, source)?;
        proof::items::<super::types::CompilerTypes>(ty, members, s)
    }
    fn call(
        &mut self,
        env: &Env,
        path: &TempPath,
        args: &[Spanned<TempType>],
        item: Option<TypeIndex>,
    ) -> Checked<Methods> {
        call(env, self.c, self.s, path, args, item, self.span)
    }
    fn interface(
        &mut self,
        env: &mut Env,
        target: &Spanned<TempType>,
        parameters: &[TempGenericParam],
        requirements: &[Spanned<TempConstraints>],
    ) -> Checked<Methods> {
        interface::interface(
            env,
            self.c,
            self.s,
            target,
            parameters,
            requirements,
            self.span,
        )
    }
}
