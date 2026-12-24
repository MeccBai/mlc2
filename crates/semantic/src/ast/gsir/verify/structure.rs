//! Compatibility of known outer types without materializing an application.
use super::*;

impl Context<'_> {
    pub(super) fn structure_proof(&self, expected: TypeIndex, actual: TypeIndex) -> ProofResult {
        use ProofResult::*;
        use mlc_core::CompileType::*;
        let a = self.s.get_type(expected).unqualified(self.s);
        let b = self.s.get_type(actual).unqualified(self.s);
        if matches!(a, TypePack(_)) || matches!(b, TypePack(_)) {
            return Deferred(DeferredReason::PackWidth);
        }
        if matches!(a, Generic(_)) || matches!(b, Generic(_)) {
            return Deferred(DeferredReason::Projection);
        }
        if expected.type_check(true, &actual, self.s) {
            return Proven;
        }
        let symbolic = expected.is_generic(self.s) || actual.is_generic(self.s);
        if self
            .initializer_unit(expected)
            .is_some_and(|u| u.resource.is_some())
            && !actual.has_res(self.s)
        {
            return Deferred(DeferredReason::ResourceBinding);
        }
        match (a, b) {
            (Ref(x), Ref(y)) if symbolic => {
                if x.level != y.level || (x.mut_base && !y.mut_base) {
                    return Rejected;
                }
                self.type_proof(x.base, y.base)
            }
            (List(x), List(y)) if symbolic => {
                if x.length != y.length {
                    return Rejected;
                }
                self.type_proof(x.element_type, y.element_type)
            }
            (Unit(x), Unit(y)) if symbolic => {
                let (Some(left), Some(right)) = (&x.application, &y.application) else {
                    return if x.is_tuple() || y.is_tuple() {
                        Deferred(DeferredReason::PackWidth)
                    } else {
                        Rejected
                    };
                };
                if !left.same_template(right) {
                    return Rejected;
                }
                mlc_gsir::verify::sequence_proof(
                    &left.arguments,
                    &right.arguments,
                    |t| self.is_spread(t),
                    |l, r| self.type_proof(l, r),
                )
            }
            (Function(_), Function(_)) | (List(_), Str) if symbolic => {
                Deferred(DeferredReason::Specialization)
            }
            _ => Rejected,
        }
    }
}
