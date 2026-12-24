//! A deferred obligation is rechecked by ordinary specialization. It is never
//! positive evidence for a capability. Known contradictions take precedence.
use super::{Signature, positions::Positions};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeferredReason {
    PackWidth,
    Projection,
    OperandType,
    ConstantValue,
    ResourceBinding,
    Specialization,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum ProofResult {
    Proven,
    Rejected,
    Deferred(DeferredReason),
}

impl ProofResult {
    pub fn known(ok: bool) -> Self {
        if ok { Self::Proven } else { Self::Rejected }
    }

    pub fn and(self, rhs: Self) -> Self {
        match (self, rhs) {
            (Self::Rejected, _) | (_, Self::Rejected) => Self::Rejected,
            (Self::Proven, other) => other,
            (other, _) => other,
        }
    }
}

/// Compare aligned positions only. No expansion can erase an incompatible
/// prefix, suffix, or a minimum length greater than the other fixed width.
pub fn sequence_proof<T: Copy>(
    left: &[T],
    right: &[T],
    spread: impl Fn(T) -> bool,
    compare: impl Fn(T, T) -> ProofResult,
) -> ProofResult {
    use ProofResult::*;
    let positions = |items: &[T]| {
        Positions::new(
            items.len(),
            items
                .iter()
                .enumerate()
                .filter_map(|(i, &t)| spread(t).then_some(i)),
        )
    };
    let (a, b) = (positions(left), positions(right));
    if (a.fixed() && b.minimum() > left.len()) || (b.fixed() && a.minimum() > right.len()) {
        return Rejected;
    }
    let mut result = if a.fixed() && b.fixed() {
        Proven
    } else {
        Deferred(DeferredReason::PackWidth)
    };
    for (i, &l) in left.iter().enumerate() {
        if let Some(j) = a.index(i, &b) {
            result = result.and(compare(l, right[j]));
            if result == Rejected {
                break;
            }
        }
    }
    result
}

impl<T: Copy> Signature<T> {
    pub fn prove(
        self,
        need: Self,
        spread: impl Fn(T) -> bool,
        same: impl Fn(T, T) -> bool,
    ) -> ProofResult {
        if !self.params.iter().chain(&need.params).any(|&t| spread(t)) {
            return ProofResult::known(self.matches(need, same));
        }
        if self.env != need.env
            || !match (self.result, need.result) {
                (Some(l), Some(r)) => same(l, r),
                (None, None) => true,
                _ => false,
            }
        {
            return ProofResult::Rejected;
        }
        sequence_proof(&self.params, &need.params, spread, |a, b| {
            ProofResult::known(same(a, b))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ProofResult::*;
    #[test]
    fn partial_signatures_keep_both_anchors_and_result() {
        let sig = |params: &[u8], result, env| Signature {
            params: params.to_vec(),
            result: Some(result),
            env,
        };
        let check = |params: &[u8], r, e| {
            sig(&[1, 0, 2], 3, 1).prove(sig(params, r, e), |x| x == 0, |a, b| a == b)
        };
        assert_eq!(check(&[1, 2], 3, 1), Deferred(DeferredReason::PackWidth));
        assert_eq!(check(&[1, 4, 2], 3, 1), Deferred(DeferredReason::PackWidth));
        for bad in [
            check(&[9, 0, 2], 3, 1),
            check(&[1, 0, 8], 3, 1),
            check(&[1], 3, 1),
            check(&[1, 0, 2], 4, 1),
            check(&[1, 0, 2], 3, 0),
        ] {
            assert_eq!(bad, Rejected);
        }
    }
}
