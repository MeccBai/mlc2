//! A borrowed view of the type facts needed for abstract checking. The compiler
//! supplies the opaque identities. No concrete declaration or arena is stored.
use super::*;
use crate::capability::Summary;
use mlc_core::{BaseType, DataType};
use std::hash::Hash;
pub enum Projection<'a, T> {
    Associated(T, &'a str),
    Callable(T),
    Other,
}
pub enum Shape<'a, T, I> {
    Base(&'a BaseType),
    Generic {
        id: I,
        projection: Option<Projection<'a, T>>,
        pack: bool,
        arguments: &'a [T],
    },
    Reference {
        base: T,
        mutable: bool,
        owned: bool,
    },
    List(T),
    Pack(&'a [T]),
    Application(&'a [T]),
    Other,
}
pub trait TypeSystem {
    type Type: Copy + Eq + Hash;
    type Id: Copy + Eq + Hash;
    fn empty(&self, t: Self::Type) -> bool;
    fn unqualified(&self, t: Self::Type) -> Self::Type;
    fn shape(&self, t: Self::Type) -> Shape<'_, Self::Type, Self::Id>;
    fn summary(&self, t: Self::Type) -> Option<&Summary<Self::Id>>;
    fn make_ref(&mut self, t: Self::Type, mutable: bool) -> Self::Type;
    fn is_ref(&self, t: Self::Type) -> bool;
    fn deref(&mut self, t: Self::Type) -> Ty<Self>;
    fn type_parameter(&self, name: &str) -> Ty<Self>;
    fn named_type(&self, name: &str) -> Ty<Self>;
    fn application(&mut self, base: &TempPath, args: &[Spanned<TempType>]) -> Ty<Self>;
    fn bool_type(&self) -> Self::Type;
    fn structural_proof(&self, expected: Self::Type, actual: Self::Type) -> ProofResult;
    fn assignment_proof(
        &mut self,
        expected: Self::Type,
        actual: Self::Type,
        span: Span,
    ) -> ProofResult;
    fn defer(&mut self, reason: DeferredReason, span: Span);
    fn rejected(&mut self, proof: ProofResult, span: Span) -> bool {
        match proof {
            ProofResult::Proven => false,
            ProofResult::Rejected => true,
            ProofResult::Deferred(reason) => {
                self.defer(reason, span);
                false
            }
        }
    }
    fn display(&self, t: Self::Type) -> String;
    fn diagnostic(&mut self, span: Span, message: String);
    fn compatible_operand(&mut self, expected: Ty<Self>, actual: Ty<Self>, value: &Operand);

    fn resolve(&mut self, t: &TempType) -> Ty<Self> {
        match t {
            TempType::Associated(_, inner) => self.resolve(&inner.0),
            TempType::Generic { base, args } => self.application(base, args),
            TempType::Reference { inner, mutable } => {
                let ty = self.resolve(&inner.0)?;
                Some(self.make_ref(ty, *mutable))
            }
            TempType::Path(p) => {
                let name = p.segments.join("::");
                self.type_parameter(&name)
                    .or_else(|| self.named_type(&name))
            }
            _ => None,
        }
    }
    fn check_projection(&mut self, t: Self::Type, span: Span, seen: &mut HashSet<Self::Type>) {
        if self.empty(t) || !seen.insert(t) {
            return;
        }
        match self.shape(t) {
            Shape::Generic {
                projection: Some(Projection::Associated(owner, name)),
                ..
            } if matches!(self.shape(owner), Shape::Generic { .. })
                && !self.summary(owner).is_some_and(|s| s.associated(name)) =>
            {
                self.diagnostic(
                    span,
                    format!("Missing associated type requirement `using {name}`"),
                );
            }
            Shape::Generic {
                projection: Some(Projection::Callable(owner)),
                ..
            } if matches!(self.shape(owner), Shape::Generic { pack: false, .. })
                && !self.summary(owner).is_some_and(|s| {
                    [Operator::Call, Operator::CallMut, Operator::CallOnce]
                        .iter()
                        .any(|op| s.operator(op))
                }) =>
            {
                self.diagnostic(
                    span,
                    "A callable projection requires a declared Call signature".into(),
                );
            }
            Shape::Reference { base, .. } | Shape::List(base) => {
                self.check_projection(base, span, seen)
            }
            Shape::Application(args) | Shape::Pack(args) => {
                let args = args.to_vec();
                for arg in args {
                    self.check_projection(arg, span, seen);
                }
            }
            _ => {}
        }
    }
    fn boolean(&mut self, ty: Ty<Self>, span: Span) {
        if let Some(t) = ty
            && !self.empty(t)
            && matches!(self.shape(t), Shape::Generic { .. } | Shape::Base(_))
        {
            self.compatible(Some(self.bool_type()), ty, span);
        }
    }
    // Equality may be written in either direction and can refer to another bound argument.
    fn proves_one_of(&self, t: Self::Type, candidates: &[Self::Type]) -> bool {
        let Shape::Generic { arguments, .. } = self.shape(t) else {
            return false;
        };
        let Some(summary) = self.summary(t) else {
            return false;
        };
        summary.equals_any(|symbol| {
            if let Some(slot) = symbol
                .strip_prefix("$arg")
                .and_then(|s| s.parse::<usize>().ok())
            {
                let Some(&arg) = slot.checked_sub(1).and_then(|i| arguments.get(i)) else {
                    return false;
                };
                return !self.empty(arg)
                    && candidates
                        .iter()
                        .any(|&c| self.unqualified(c) == self.unqualified(arg));
            }
            candidates
                .iter()
                .any(|&c| matches!(self.shape(c), Shape::Base(base) if base.name() == symbol))
        })
    }
    fn type_proof(&self, a: Self::Type, b: Self::Type) -> ProofResult {
        use ProofResult::*;
        if self.empty(a) || self.empty(b) {
            return Deferred(DeferredReason::PackWidth);
        }
        if self.unqualified(a) == self.unqualified(b) {
            return Proven;
        }
        match (self.shape(a), self.shape(b)) {
            (Shape::Base(x), Shape::Base(y)) => {
                if (x.data_type() == DataType::Boolean) != (y.data_type() == DataType::Boolean) {
                    Rejected
                } else {
                    Deferred(DeferredReason::ConstantValue)
                }
            }
            (Shape::Generic { .. }, Shape::Generic { .. } | Shape::Base(_))
            | (Shape::Base(_), Shape::Generic { .. }) => {
                if self.proves_one_of(a, &[b]) || self.proves_one_of(b, &[a]) {
                    return Proven;
                }
                for t in [a, b] {
                    match self.shape(t) {
                        Shape::Generic { pack: true, .. } => {
                            return Deferred(DeferredReason::PackWidth);
                        }
                        Shape::Generic {
                            projection: Some(_),
                            ..
                        } => return Deferred(DeferredReason::Projection),
                        _ => {}
                    }
                }
                Rejected
            }
            _ => self.structural_proof(a, b),
        }
    }
    fn compatible(&mut self, expected: Ty<Self>, actual: Ty<Self>, span: Span) {
        // No expected type means there is no contextual obligation.
        let Some(a) = expected else { return };
        let Some(b) = actual else {
            return self.defer(DeferredReason::OperandType, span);
        };
        if self.empty(a) || self.empty(b) {
            return self.defer(DeferredReason::PackWidth, span);
        }
        let proof = self.assignment_proof(a, b, span);
        if self.rejected(proof, span) {
            self.diagnostic(
                span,
                format!(
                    "Expected `{}`, found `{}`",
                    self.display(a),
                    self.display(b)
                ),
            );
        }
    }
}
