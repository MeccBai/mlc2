//! Call classification, generic prefix planning, argument expansion and call operands.
use mlc_elir::{Callee, ElirError, Model, OperandInput, OperandSource};
use mlc_syntax::parser::out::{Span, Spanned, TempCallee, TempExpr, TempPath, TempType};

/// Validate the full call and return the number of named, non-receiver parameters.
pub fn fixed_params<T>(params: &[(T, String)], receiver: bool, supplied: usize) -> Option<usize> {
    let variadic = params.last().is_some_and(|(_, name)| name == "...");
    let fixed = params.len() - usize::from(variadic);
    let count = supplied.checked_sub(usize::from(receiver))?;
    (count == fixed || (variadic && count > fixed)).then_some(fixed)
}

#[test]
fn receiver_precedes_variadic_tail() {
    let args = [((), "x".into()), ((), "...".into())];
    assert_eq!(fixed_params(&args, true, 1), None);
    assert_eq!(fixed_params(&args, true, 2), Some(1));
    assert_eq!(fixed_params(&args, true, 5), Some(1));
    assert_eq!(fixed_params(&args[..1], false, 2), None);
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target<I> {
    Direct(I),
    Inferred(I),
    Explicit(I),
}

pub fn target<I>(
    callee: &TempCallee,
    lookup: impl FnOnce(&TempPath) -> Option<(I, bool)>,
) -> Option<Target<I>> {
    let path = match callee {
        TempCallee::GenericPath { path, .. } | TempCallee::PartialPath { path, .. } => path,
        TempCallee::Expr(expr) => {
            let TempExpr::Path(path) = &expr.0 else {
                return None;
            };
            path
        }
        _ => return None,
    };
    let (index, generic) = lookup(path)?;
    match (callee, generic) {
        (TempCallee::GenericPath { .. }, true) => Some(Target::Explicit(index)),
        (_, true) => Some(Target::Inferred(index)),
        (TempCallee::Expr(_), false) => Some(Target::Direct(index)),
        _ => None,
    }
}

pub struct Plan<I> {
    pub target: Target<I>,
    pub types: Vec<Spanned<TempType>>,
    pub pipeline: bool,
}

/// A trailing argument pack is inferred even for a syntactically explicit call.
/// Reject prefixes that consume every parameter of an inferred call.
pub fn plan<I: Copy>(
    target: Target<I>,
    callee: TempCallee,
    span: Span,
    generics: impl FnOnce(I) -> (usize, bool),
) -> Option<Plan<I>> {
    let pipeline = matches!(&callee, TempCallee::Expr(callee) if callee.1.start > span.start);
    let types = match callee {
        TempCallee::GenericPath { args, .. } | TempCallee::PartialPath { args, .. } => args,
        _ => {
            return Some(Plan {
                target,
                types: Vec::new(),
                pipeline,
            });
        }
    };
    let (Target::Inferred(i) | Target::Explicit(i)) = target else {
        unreachable!("generic path")
    };
    let (count, pack) = generics(i);
    let target = if pack || matches!(target, Target::Inferred(_)) {
        if types.len() >= count {
            return None;
        }
        Target::Inferred(i)
    } else {
        target
    };
    Some(Plan {
        target,
        types,
        pipeline,
    })
}

pub fn specialize_params<T: Copy>(
    params: &mut [T],
    args: &[Spanned<TempExpr>],
    mut specialize: impl FnMut(T, Span) -> Result<T, ElirError>,
) -> Result<(), ElirError> {
    for (ty, (expr, span)) in params.iter_mut().zip(args) {
        if matches!(
            expr,
            TempExpr::Call { .. } | TempExpr::Group(_) | TempExpr::Init { .. } | TempExpr::Array(_)
        ) {
            *ty = specialize(*ty, *span)?;
        }
    }
    Ok(())
}

/// Empty spreads have no parameter slots, but still participate in evaluation order.
pub struct EmptySpreads<T>(Vec<(usize, T)>);
impl<T> Default for EmptySpreads<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}
impl<T> EmptySpreads<T> {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn push(&mut self, at: usize, value: T) {
        self.0.push((at, value));
    }
    pub fn after_receiver(&mut self) {
        for (at, _) in &mut self.0 {
            *at += 1;
        }
    }
    pub fn insert(self, values: &mut Vec<T>, offset: usize) {
        for (at, input) in self.0.into_iter().rev() {
            values.insert(at + offset, input);
        }
    }
}

pub type Arguments<V, E> = (Vec<(Span, V)>, EmptySpreads<E>);
pub trait ArgumentHost<T, V, E> {
    fn pack_len(&self, name: &str) -> Option<usize>;
    fn resolve(&mut self, arg: Spanned<TempExpr>, expected: Option<T>) -> Result<V, ElirError>;
    fn spread(&mut self, value: V, span: Span, out: &mut Arguments<V, E>) -> Result<(), ElirError>;
    fn invalid_count(&mut self, span: Span) -> ElirError;
}

pub fn arguments<T: Copy, V, E>(
    host: &mut dyn ArgumentHost<T, V, E>,
    args: impl IntoIterator<Item = Spanned<TempExpr>>,
    params: &[T],
) -> Result<Arguments<V, E>, ElirError> {
    let mut out = (Vec::new(), EmptySpreads::default());
    for arg in args {
        let span = arg.1;
        if let TempExpr::Path(path) = &arg.0
            && let [name] = path.segments.as_slice()
            && let Some(count) = host.pack_len(name)
        {
            for i in 0..count {
                let expr = TempExpr::Path(TempPath {
                    segments: vec![format!("$args:{name}:{i}")],
                });
                out.0.push((span, host.resolve((expr, span), None)?));
            }
            continue;
        }
        if let TempExpr::Call {
            callee: TempCallee::Expr(callee),
            args,
        } = &arg.0
            && matches!(&callee.0,TempExpr::Path(path) if path.segments==["$tuple_args"])
        {
            let [tuple] = args.as_slice() else {
                return Err(host.invalid_count(span));
            };
            let value = host.resolve(tuple.clone(), None)?;
            host.spread(value, span, &mut out)?;
            continue;
        }
        let expected = params.get(out.0.len()).copied();
        out.0.push((span, host.resolve(arg, expected)?));
    }
    Ok(out)
}

pub enum IndirectTarget<M: Model> {
    Pointer(Box<OperandSource<M>>),
    Bound {
        owner: M::TypeIndex,
        data: M::TypeIndex,
        mutable: bool,
        table: M::TypeIndex,
        row: M::TypeIndex,
        slot: usize,
        method: M::TypeIndex,
    },
}

pub fn source<M: Model>(
    index: M::FuncIndex,
    pointer: Option<IndirectTarget<M>>,
    values: Vec<OperandInput<M>>,
    effects: EmptySpreads<OperandInput<M>>,
    pipeline: bool,
    result_type: Option<M::TypeIndex>,
    span: Span,
) -> OperandSource<M> {
    let mut values = values;

    effects.insert(
        &mut values,
        usize::from(matches!(pointer, Some(IndirectTarget::Bound { .. }))),
    );
    match pointer {
        Some(IndirectTarget::Bound {
            owner,
            data,
            mutable,
            table,
            row,
            slot,
            method,
        }) => {
            let mut values = values;
            let base = Box::new(values.remove(0).source);
            OperandSource::BoundCall {
                base,
                owner,
                data,
                mutable,
                table,
                row,
                slot,
                method,
                signature: index,
                values,
                result_type,
                span,
            }
        }
        Some(IndirectTarget::Pointer(pointer)) => OperandSource::IndirectCall {
            result_type,
            pointer,
            signature: index,
            pipeline,
            values,
            span,
        },
        None => OperandSource::Call {
            result_type,
            callee: Callee::Function(index),
            pipeline,
            values,
            span,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_path_requires_template_and_infers_its_trailing_pack() {
        let callee = TempCallee::GenericPath {
            path: TempPath {
                segments: vec!["f".into()],
            },
            args: vec![],
        };
        assert_eq!(target(&callee, |_| Some((7, false))), None);
        let resolved = target(&callee, |_| Some((7, true))).unwrap();
        assert_eq!(resolved, Target::Explicit(7));
        let plan = plan(resolved, callee, (0..1).into(), |_| (1, true)).unwrap();
        assert_eq!(plan.target, Target::Inferred(7));
    }

    #[test]
    fn empty_spreads_keep_source_order_after_receiver() {
        let mut effects = EmptySpreads::default();
        effects.push(0, "first");
        effects.push(0, "second");
        effects.push(1, "third");
        effects.after_receiver();
        let mut args = vec!["self", "arg"];
        effects.insert(&mut args, 0);
        assert_eq!(args, ["self", "first", "second", "arg", "third"]);
    }
}
