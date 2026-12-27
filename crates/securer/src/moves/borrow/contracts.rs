//! Completion is an obligation of the individual binding. A missing entry
//! means there is no outstanding obligation, including after a successful join.
use super::*;
use mlc_semantic::ast::linear::Init;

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
    pending: Vec<(Place, bool)>,
}
impl Obligations {
    pub(super) fn lock(&mut self, b: &Place) {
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
        if self.pending.iter().any(|(v, _)| &v.root == b) {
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
            .position(|(b, definite)| *definite && b == place)
            .ok_or(error)?;
        self.pending.swap_remove(index);
        Ok(place.clone())
    }
    fn pending_error(place: &Place) -> SafetyError {
        SafetyError {
            kind: SafetyErrorKind::PendingTask,
            span: place.root.declaration,
        }
    }
    pub(super) fn leave(&self, scope: ScopeTag) -> Result<(), SafetyError> {
        if let Some((place, _)) = self.pending.iter().find(|(p, _)| p.scope == scope) {
            return Err(Self::pending_error(place));
        }
        Ok(())
    }
    pub(super) fn finish(&self) -> Result<(), SafetyError> {
        if let Some((place, _)) = self.pending.first() {
            return Err(Self::pending_error(place));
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
    mlc_semantic::ast::types::contains_atomic(ty, symbols)
}
