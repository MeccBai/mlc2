//! Signature checks shared by direct calls and abstract interface dispatch.
use super::positions::Positions;
use super::*;
use std::collections::HashMap;

fn supplied<H: Calls + ?Sized>(host: &H, actual: &[Ty<H>]) -> Positions {
    // An empty slot marks tuple expansion. None is an ordinary, unresolved value.
    Positions::new(
        actual.len(),
        actual.iter().enumerate().filter_map(|(i, t)| {
            t.is_some_and(|t| host.empty(t) || host.is_spread(t))
                .then_some(i)
        }),
    )
}

pub struct Signature<T> {
    pub params: Vec<T>,
    pub env: usize,
    pub result: Option<T>,
}

impl<T> Signature<T> {
    pub fn matches(self, need: Self, same: impl Fn(T, T) -> bool) -> bool {
        self.env == need.env
            && self.params.len() == need.params.len()
            && self
                .params
                .into_iter()
                .zip(need.params)
                .all(|(a, b)| same(a, b))
            && match (self.result, need.result) {
                (Some(a), Some(b)) => same(a, b),
                (None, None) => true,
                _ => false,
            }
    }
}

pub trait Calls: Properties {
    fn is_spread(&self, ty: Self::Type) -> bool;
    fn unresolved(&self, params: &[Self::Type]) -> bool;
    fn is_generic(&self, ty: Self::Type) -> bool;
    fn is_async(&self, ty: Self::Type) -> bool;
    fn arity_error(&mut self, span: Span);
    fn infer_argument(
        &mut self,
        expected: Self::Type,
        found: Self::Type,
        bindings: &mut HashMap<Self::Id, Self::Type>,
        names: &HashMap<String, Self::Id>,
        span: Span,
    );
    fn require_bound(
        &mut self,
        id: Self::Id,
        given: Self::Type,
        bindings: &HashMap<Self::Id, Self::Type>,
        span: Span,
    );
    /// Argument inference wins over contextual hints. Fill only missing slots,
    /// then validate the complete set of available evidence together.
    fn complete_bindings(
        &mut self,
        names: &HashMap<String, Self::Id>,
        bindings: &mut HashMap<Self::Id, Self::Type>,

        span: Span,
    );
    fn resolve_result(
        &mut self,
        ty: Self::Type,
        bindings: &HashMap<Self::Id, Self::Type>,
        span: Span,
    ) -> Ty<Self>;

    /// Builtins have exact arity and inspect the syntax of fixed arguments
    /// (e.g. atomic orders). Keep those operands paired with their type.
    fn builtin_indices(
        &mut self,
        actual: &[Ty<Self>],
        width: usize,
        span: Span,
    ) -> Option<Vec<Option<usize>>> {
        let given = supplied(self, actual);
        if given.fixed() {
            return None;
        }
        self.defer(DeferredReason::PackWidth, span);
        if given.minimum() > width {
            return None; // validate_counts reports the original arity.
        }
        let expected = Positions::exact(width);
        Some((0..width).map(|i| expected.index(i, &given)).collect())
    }

    /// Return only indices whose correspondence is known without instantiation.
    /// A missing formal stands for a variadic slot, a missing actual for a
    /// single unresolved value. An empty actual is a spread marker.
    fn argument_indices<I: ExactSizeIterator<Item = Ty<Self>>>(
        &mut self,
        params: I,
        environment: usize,
        actual: &[Ty<Self>],
        span: Span,
    ) -> impl Iterator<Item = (usize, usize)> + use<I, Self> {
        let spread = |t| self.empty(t) || self.is_spread(t);
        let mut expected = Positions::new(
            params.len(),
            params
                .enumerate()
                .filter_map(|(i, t)| t.is_none_or(spread).then_some(i)),
        );
        let given = supplied(self, actual);
        if !given.fixed() || !expected.fixed() {
            self.defer(DeferredReason::PackWidth, span);
        }
        let required = expected.minimum().saturating_sub(environment);
        if (given.fixed() && given.minimum() < required)
            || (expected.fixed() && given.minimum() > expected.minimum())
            || (expected.fixed()
                && given.fixed()
                && given.minimum() != required
                && given.minimum() != expected.minimum())
        {
            self.arity_error(span);
        }
        if environment > 0 && (!expected.fixed() || given.minimum() <= required) {
            // Supplied and implicit environments give different end positions.
            expected = expected.prefix_only();
        }
        (0..actual.len()).filter_map(move |i| Some((i, given.index(i, &expected)?)))
    }

    #[allow(clippy::too_many_arguments)]
    fn signature_call_as(
        &mut self,
        params: &[(Self::Type, String)],
        environment: usize,
        names: &HashMap<String, Self::Id>,
        ret: Ty<Self>,
        mut bindings: HashMap<Self::Id, Self::Type>,
        actual: &[Ty<Self>],
        hints: HashMap<Self::Id, Self::Type>,
        span: Span,
    ) -> Ty<Self> {
        let types = params
            .iter()
            .map(|(ty, name)| (name != "...").then_some(*ty));
        for (i, j) in self.argument_indices(types, environment, actual, span) {
            let expected = &params[j].0;
            let Some(found) = actual[i] else {
                continue;
            };
            if !self.is_generic(*expected) {
                self.compatible(Some(*expected), Some(found), span);
            } else if let Shape::Generic { id, .. } = self.shape(*expected)
                && let Some(&bound) = bindings.get(&id)
            {
                self.compatible(Some(bound), Some(found), span);
            } else {
                self.infer_argument(*expected, found, &mut bindings, names, span);
            }
        }
        for (id, ty) in hints {
            bindings.entry(id).or_insert(ty);
        }
        if bindings.len() < names.len() {
            self.complete_bindings(names, &mut bindings, span);
        }
        for (&id, &given) in &bindings {
            self.require_bound(id, given, &bindings, span);
        }
        let ty = ret.filter(|t| !self.empty(*t))?;
        if self.is_async(ty)
            && (!self.sendable_bound(ty, &bindings)
                || actual.iter().flatten().any(|t| !self.sendable(*t)))
        {
            self.diagnostic(
                span,
                "A cross-thread call requires Send for arguments and result".into(),
            );
        }
        self.resolve_result(ty, &bindings, span)
    }

    fn apply_requirement(
        &mut self,
        sig: Signature<Self::Type>,
        op: Option<&Operator>,
        args: &[Ty<Self>],
        span: Span,
    ) -> Ty<Self> {
        let types = sig.params.iter().copied().map(Some);
        for (i, j) in self.argument_indices(types, sig.env, args, span) {
            let expected = sig.params[j];
            let Some(actual) = args[i] else {
                continue;
            };
            let expected = if op.is_some_and(|o| !o.is_call())
                && self.is_ref(expected)
                && !self.is_ref(actual)
            {
                self.deref(expected)?
            } else {
                expected
            };
            self.compatible(Some(expected), Some(actual), span);
        }
        if op == Some(&Operator::Dereference) && sig.result.is_some_and(|t| self.is_ref(t)) {
            return self.deref(sig.result?);
        }
        sig.result
    }
}
