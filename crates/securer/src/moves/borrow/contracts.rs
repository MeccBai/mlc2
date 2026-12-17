//! Completion is an obligation of the individual binding. A missing entry
//! means there is no outstanding obligation, including after a successful join.
use super::*;
use mlc_core::ast::linear::Init;

pub(super) fn creates(inst: &ExprInst, symbols: &dyn TypeLookup) -> bool {
    match inst {
        ExprInst::Call {
            result_type: Some(ty),
            ..
        }
        | ExprInst::Initialize {
            init: Init::Aggregate { owner: ty, .. },
            ..
        } => ty.is_async(symbols),
        _ => false,
    }
}

#[derive(Default, Clone)]
pub(super) struct Obligations {
    // An active obligation may be pending on every path or only some of them.
    pending: Vec<(VariableId, bool)>,
}
impl Obligations {
    pub(super) fn lock(&mut self, b: &VariableId) {
        self.pending.push((b.clone(), true));
    }
    pub(super) fn merge(&mut self, other: Self) {
        for (b, definite) in &mut self.pending {
            *definite &= other.pending.iter().any(|(v, d)| v == b && *d);
        }
        for (b, _) in other.pending {
            if !self.pending.iter().any(|(v, _)| v == &b) {
                self.pending.push((b, false));
            }
        }
    }
    pub(super) fn size(&self) -> usize {
        self.pending
            .iter()
            .map(|(_, definite)| if *definite { 1 } else { 2 })
            .sum()
    }
    pub(super) fn ensure_free(&self, b: &VariableId, span: Span) -> Result<(), SafetyError> {
        if self.pending.iter().any(|(v, _)| v == b) {
            return Err(SafetyError {
                kind: SafetyErrorKind::LockedTransfer,
                span,
            });
        }
        Ok(())
    }
    pub(super) fn unlock(
        &mut self,
        receiver: &Origins,
        trace: &Trace,
        span: Span,
    ) -> Result<Place, SafetyError> {
        let error = SafetyError {
            kind: SafetyErrorKind::InvalidUnlock,
            span,
        };
        if receiver.len() != 1 {
            return Err(error);
        }
        let place = &trace.loans[*receiver.first().unwrap()].place;
        if !place.projections.is_empty() {
            return Err(error);
        }
        let index = self
            .pending
            .iter()
            .position(|(b, definite)| *definite && *b == place.root)
            .ok_or(error)?;
        self.pending.swap_remove(index);
        Ok(place.clone())
    }
    pub(super) fn leave(&self, b: &VariableId) -> Result<(), SafetyError> {
        if self.pending.iter().any(|(v, _)| v == b) {
            return Err(SafetyError {
                kind: SafetyErrorKind::PendingTask,
                span: b.declaration,
            });
        }
        Ok(())
    }
    pub(super) fn finish(&self) -> Result<(), SafetyError> {
        if let Some((b, _)) = self.pending.first() {
            self.leave(b)?;
        }
        Ok(())
    }
}

pub(super) fn copies_atomic(value: &ExprResult, symbols: &dyn TypeLookup) -> bool {
    let ty = match value {
        ExprResult::Variable { id, .. } | ExprResult::Global { id, .. } => id.ty,
        ExprResult::TypedPlace(t) | ExprResult::TypedValue(t) => t.ty,
        _ => return false,
    };
    contains_atomic(ty, symbols)
}

fn contains_atomic(ty: TypeIndex, symbols: &dyn TypeLookup) -> bool {
    use mlc_core::ast::attribute::UnitAttribute;
    if ty.is_empty() {
        return false;
    }
    match symbols.get_type(ty).unqualified(symbols) {
        CompileType::Unit(u) => {
            u.attributes.contains(&UnitAttribute::Atomic)
                || u.variant.as_ref().map_or_else(
                    || {
                        u.members
                            .iter()
                            .any(|m| contains_atomic(m.member_type, symbols))
                    },
                    |union| {
                        union
                            .candidates
                            .iter()
                            .any(|ty| contains_atomic(*ty, symbols))
                    },
                )
        }
        CompileType::List(l) => contains_atomic(l.element_type, symbols),
        _ => false,
    }
}
