//! Concrete capability proofs. All environments are local to one proof branch.
use mlc_core::{FileId, Marks};
use mlc_syntax::parser::out::{Spanned, TempGeneric, TempGenericParam, TempPath, TempType};
use std::{cell::RefCell, collections::HashMap, thread::LocalKey};

type Ty = Spanned<TempType>;
type Checked<T> = Result<T, String>;
pub fn plain(t: &TempType) -> &TempType {
    match t {
        TempType::Associated(_, inner) => plain(&inner.0),
        _ => t,
    }
}
pub fn bare(t: &TempType) -> Option<&str> {
    if let TempType::Path(p) = plain(t)
        && let [name] = p.segments.as_slice()
    {
        Some(name)
    } else {
        None
    }
}

pub fn argument_marks(receiver: Option<u32>, arguments: &[Ty]) -> Vec<Marks> {
    std::iter::once(receiver.into_iter().map(|slot| (0, slot)).collect())
        .chain(arguments.iter().map(|(t, _)| t.slot_marks()))
        .collect()
}

#[derive(Clone)]
pub struct Bindings<I> {
    pub consumer: Option<FileId>,
    pub types: HashMap<String, I>,
    pub marks: HashMap<String, Vec<Marks>>,
}
impl<I> Default for Bindings<I> {
    fn default() -> Self {
        Self {
            consumer: None,
            types: HashMap::new(),
            marks: HashMap::new(),
        }
    }
}
impl<I: Copy + Eq> Bindings<I> {
    pub fn bind(
        def: &TempGeneric,
        variadic: bool,
        args: &[I],
        marks: &[Marks],
        consumer: FileId,
        is_pack: impl Fn(I) -> bool,
    ) -> Checked<Self> {
        if args.is_empty() || def.parameters.len() != args.len() {
            return Err(format!("wrong number of type arguments to `{}`", def.name));
        }
        let mut env = Self {
            consumer: Some(consumer),
            ..Self::default()
        };
        for (i, (param, &ty)) in def.parameters.iter().zip(args).enumerate() {
            let pack = is_pack(ty);
            if pack != (i + 1 == args.len() && variadic) {
                return Err(format!("wrong argument kind for `{}`", param.name));
            }
            env.types.insert(param.name.clone(), ty);
            let slots = if pack {
                marks.get(i..).unwrap_or_default().to_vec()
            } else {
                vec![marks.get(i).cloned().unwrap_or_default()]
            };
            env.marks.insert(param.name.clone(), slots);
        }
        env.types.insert("Self".into(), args[0]);
        env.marks
            .insert("Self".into(), env.marks[&def.parameters[0].name].clone());
        Ok(env)
    }

    pub(crate) fn join(&mut self, left: Self, right: Self) {
        for (k, t) in left.types {
            if right.types.get(&k) == Some(&t) {
                self.types.insert(k, t);
            }
        }
    }

    pub fn slots(&self, t: &TempType) -> Vec<Marks> {
        let explicit = t.slot_marks();
        if let Some(marks) = bare(t).and_then(|n| self.marks.get(n)) {
            if explicit.is_empty() {
                return marks.clone();
            }
            return vec![explicit; marks.len()];
        }
        vec![explicit]
    }

    pub fn resolve<S: ?Sized>(
        &self,
        context: &mut S,
        t: &Ty,
        void: I,
        project: impl Copy + Fn(&S, I, &str) -> Checked<I>,
        fallback: impl FnOnce(&mut S, &Ty) -> Checked<I>,
    ) -> Checked<I> {
        if bare(&t.0) == Some("void") {
            return Ok(void);
        }
        if let TempType::Path(p) = plain(&t.0)
            && let [root, members @ ..] = p.segments.as_slice()
            && let Some(&owner) = self.types.get(root)
        {
            return members
                .iter()
                .try_fold(owner, |ty, member| project(context, ty, member));
        }
        if let TempType::Projection(base, member) = plain(&t.0) {
            let ty = self.resolve(context, base, void, project, fallback)?;
            return project(context, ty, member);
        }
        fallback(context, t)
    }

    pub fn arguments(
        &self,
        subject: Option<I>,
        raw: &[Ty],
        mut resolve: impl FnMut(&Ty) -> Checked<I>,
    ) -> Checked<(Vec<I>, Vec<Marks>)> {
        let mut args = subject.into_iter().collect::<Vec<_>>();
        let mut marks = vec![vec![]; args.len()];
        for t in raw {
            args.push(resolve(t)?);
            marks.extend(self.slots(&t.0));
        }
        Ok((args, marks))
    }

    pub fn bounds(
        &self,
        params: &[TempGenericParam],
        mut check: impl FnMut(I, &TempPath, &[Ty]) -> Checked<()>,
    ) -> Checked<()> {
        for p in params {
            if let Some((path, _)) = &p.constraint {
                let ty = *self
                    .types
                    .get(&p.name)
                    .ok_or_else(|| format!("cannot infer `{}`", p.name))?;
                check(ty, path, &p.constraint_args)?;
            }
        }
        Ok(())
    }
}

/// Reentrant type projections must see the same active set on this worker.
/// No borrow of the stack survives a callback into the compiler.
pub type Stack<D, I> = LocalKey<RefCell<Vec<(D, Vec<I>)>>>;
pub fn enter<D: Copy + Eq + 'static, I: Copy + Eq + 'static, R>(
    stack: &'static Stack<D, I>,
    id: D,
    args: &[I],
    run: impl FnOnce() -> Checked<R>,
) -> Checked<R> {
    struct Guard<D: 'static, I: 'static>(&'static Stack<D, I>);
    impl<D, I> Drop for Guard<D, I> {
        fn drop(&mut self) {
            self.0.with_borrow_mut(|stack| {
                stack.pop();
            });
        }
    }
    let _guard = stack.with_borrow_mut(|active| {
        if active.iter().any(|(i, t)| *i == id && t == args) {
            return Err("cyclic capability proof".to_string());
        }
        active.push((id, args.to_vec()));
        Ok(Guard(stack))
    })?;
    run()
}

pub fn same<M: mlc_core::Model>(
    a: M::TypeIndex,
    b: M::TypeIndex,
    types: &(impl mlc_core::Lookup<M> + ?Sized),
    eq: impl Fn(M::TypeIndex, M::TypeIndex) -> bool,
) -> bool {
    use mlc_core::CompileType::TypePack;
    if M::is_empty(a) || M::is_empty(b) {
        return a == b;
    }
    match (types.get_type(a), types.get_type(b)) {
        (TypePack(x), TypePack(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(&i, &j)| eq(i, j))
        }
        _ => eq(a, b),
    }
}

pub fn items<M: mlc_core::Model>(
    ty: M::TypeIndex,
    members: bool,
    types: &(impl mlc_core::Lookup<M> + ?Sized),
) -> Checked<Vec<M::TypeIndex>> {
    use mlc_core::CompileType;
    if M::is_empty(ty) {
        return Err("cannot enumerate void".into());
    }
    let value = types.get_type(ty);
    match (members, value.unqualified(types)) {
        (true, CompileType::Unit(u)) => {
            let view = M::unit(u);
            Ok(match view.variant {
                Some(v) => v.candidates.clone(),
                None => view.members.iter().map(|m| m.member_type).collect(),
            })
        }
        (false, CompileType::TypePack(items)) => Ok(items.clone()),
        _ => Err(format!("cannot enumerate `{}`", value.format(types))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mlc_syntax::{
        lexer,
        parser::{self, TempGlobalStmt},
    };

    #[test]
    fn forwarding_a_pack_keeps_each_slot_until_explicitly_overridden() {
        let source = "generic Callable(F,Args:std::meta::Types) = F == F;";
        let lexed = lexer::tokenize(source).unwrap();
        let (module, errors) = parser::parse(&lexed.tokens, source.len());
        assert!(errors.is_empty(), "{errors:?}");
        let TempGlobalStmt::Generic(def) = module.unwrap().remove(0).0 else {
            panic!()
        };
        let marks = vec![vec![(0, 2)], vec![(0, 4)], vec![(1, 9)]];
        let bind =
            |args: &[usize]| Bindings::bind(&def, true, args, &marks, FileId::new(4), |ty| ty == 7);
        assert!(bind(&[7, 1]).is_err());
        let env = bind(&[1, 7]).unwrap();
        let args = TempType::Path(TempPath {
            segments: vec!["Args".into()],
        });
        assert_eq!(env.marks["Self"], marks[..1]);
        assert_eq!(env.slots(&args), marks[1..]);
        let marked = TempType::Associated(3, Box::new((args, (0..0).into())));
        assert_eq!(env.slots(&marked), vec![vec![(0, 3)], vec![(0, 3)]]);
    }

    #[test]
    fn alternatives_keep_only_identical_bindings() {
        let mut shared = Bindings::default();
        let mut left = Bindings::default();
        let mut right = Bindings::default();
        left.types.extend([
            ("Item".into(), 1),
            ("Other".into(), 2),
            ("Private".into(), 3),
        ]);
        right
            .types
            .extend([("Item".into(), 1), ("Other".into(), 4)]);
        shared.join(left, right);
        assert_eq!(shared.types, HashMap::from([("Item".to_owned(), 1)]));
    }

    #[test]
    fn proof_cycle_rejects_only_the_active_instantiation() {
        thread_local! {static ACTIVE: RefCell<Vec<(usize,Vec<usize>)>>=const{RefCell::new(Vec::new())};}
        let result = enter(&ACTIVE, 1, &[42], || {
            enter(&ACTIVE, 1, &[43], || Ok(()))?;
            enter(&ACTIVE, 1, &[42], || Ok(()))
        });
        assert_eq!(result.unwrap_err(), "cyclic capability proof");
        assert!(enter(&ACTIVE, 1, &[42], || Ok(())).is_ok());
    }
}
