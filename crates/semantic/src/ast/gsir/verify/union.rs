//! Explicit construction and implicit injection both require an exact member.
//! Do not recursively apply assignment conversions to a member's payload.
use super::*;
use mlc_expression::ast::linear::build::union_candidate;

impl Context<'_> {
    pub(super) fn union_payload_proof(
        &mut self,
        owner: TypeIndex,
        actual: TypeIndex,
        span: Span,
    ) -> ProofResult {
        let Some(declaration) = self.union_declaration(owner) else {
            return ProofResult::Rejected;
        };
        let members = declaration.candidates.clone();
        let Some(mut candidates) = self.projected_members(owner, members, span) else {
            // Substitution can also fail for a bad declaration. Do not
            // silently count that as a successful membership proof.
            if self.c.is_poisoned() {
                return ProofResult::Rejected;
            }
            return if owner.is_generic(self.s) {
                ProofResult::Deferred(DeferredReason::Specialization)
            } else {
                ProofResult::Rejected
            };
        };
        if union_candidate(actual, &candidates, self.s).is_some() {
            return ProofResult::Proven;
        }
        let actual = self.callable_result(actual, span).unwrap_or(actual);
        for member in &mut candidates {
            *member = self.callable_result(*member, span).unwrap_or(*member);
        }
        ProofResult::known(
            self.proves_one_of(actual, &candidates)
                || candidates.iter().any(|&c| self.equal_payload(c, actual)),
        )
    }

    pub(super) fn equal_payload(&self, a: TypeIndex, b: TypeIndex) -> bool {
        if a.same_argument(b, self.s) || self.proves_one_of(a, &[b]) || self.proves_one_of(b, &[a])
        {
            return true;
        }
        match (self.s.get_type(a), self.s.get_type(b)) {
            (CompileType::Generic(x), CompileType::Generic(y)) => {
                let (Some(x), Some(y)) = (
                    &self.s.get_generic(*x).projection,
                    &self.s.get_generic(*y).projection,
                ) else {
                    return false;
                };
                // allow_void affects where a projection is legal, not its type.
                x.callable_owner().is_some()
                    && y.callable_owner().is_some()
                    && !x.args
                    && !y.args
                    && x.types == y.types
            }
            (CompileType::Unit(x), CompileType::Unit(y)) => {
                let (Some(x), Some(y)) = (&x.application, &y.application) else {
                    return false;
                };
                x.same_template(y)
                    && x.const_keys == y.const_keys
                    && x.arguments.len() == y.arguments.len()
                    && x.arguments
                        .iter()
                        .zip(&y.arguments)
                        .all(|(&l, &r)| self.equal_payload(l, r))
            }
            (CompileType::Ref(x), CompileType::Ref(y)) => {
                x.level == y.level
                    && x.ownership == y.ownership
                    && x.mut_base == y.mut_base
                    && self.equal_payload(x.base, y.base)
            }
            (CompileType::List(x), CompileType::List(y)) => {
                x.length == y.length && self.equal_payload(x.element_type, y.element_type)
            }
            _ => false,
        }
    }
}
