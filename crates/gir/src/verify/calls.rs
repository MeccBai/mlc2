//! Signature checks shared by direct calls and abstract interface dispatch.
use super::*;
use std::collections::HashMap;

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
    fn resolve_result(
        &mut self,
        ty: Self::Type,
        bindings: &HashMap<Self::Id, Self::Type>,
        span: Span,
    ) -> Ty<Self>;

    fn has_spread(&self, actual: &[Ty<Self>]) -> bool {
        // An empty slot marks tuple expansion. None is an ordinary, unresolved value.
        actual
            .iter()
            .flatten()
            .any(|t| self.empty(*t) || self.is_spread(*t))
    }

    fn arity(&mut self, params: usize, environment: usize, actual: usize, span: Span) {
        if actual != params && actual + environment != params {
            self.arity_error(span);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn signature_call(
        &mut self,
        params: &[(Self::Type, String)],
        environment: usize,
        names: &HashMap<String, Self::Id>,
        ret: Ty<Self>,
        mut bindings: HashMap<Self::Id, Self::Type>,
        actual: &[Ty<Self>],
        span: Span,
    ) -> Ty<Self> {
        let spread = self.has_spread(actual);
        let fixed = params
            .iter()
            .take_while(|(ty, name)| !self.empty(*ty) && name != "..." && !self.is_spread(*ty))
            .count();
        if !spread && fixed == params.len() {
            self.arity(fixed, environment, actual.len(), span);
        }
        if !spread {
            for ((expected, _), &arg) in params.iter().take(fixed).zip(actual) {
                let Some(found) = arg.filter(|t| !self.empty(*t)) else {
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
        if !self.unresolved(&sig.params) && !self.has_spread(args) {
            self.arity(sig.params.len(), sig.env, args.len(), span);
            for (&expected, &actual) in sig.params.iter().zip(args) {
                let Some(actual) = actual.filter(|t| !self.empty(*t)) else {
                    continue;
                };
                if self.empty(expected) {
                    continue;
                }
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
        }
        if op == Some(&Operator::Dereference) && sig.result.is_some_and(|t| self.is_ref(t)) {
            return self.deref(sig.result?);
        }
        sig.result
    }
}
