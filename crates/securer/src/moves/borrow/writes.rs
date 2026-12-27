//! A write contract bounds the origins that can escape through each parameter.
use super::*;

impl Analysis<'_> {
    pub(super) fn validate_write(
        &self,
        trace: &Trace,
        dest: &Place,
        ids: &Origins,
        span: Span,
    ) -> Result<(), SafetyError> {
        if !self.external(dest) {
            return Ok(());
        }
        let error = SafetyError {
            kind: SafetyErrorKind::EscapingStore,
            span,
        };
        let params = self.body.parameters();
        let target = params
            .iter()
            .position(|p| *p == dest.root)
            .ok_or(error.clone())?;
        let edges = &self.body.contract.writes;
        if !edges.iter().any(|&(_, to)| to == target) {
            return Err(error);
        }
        // The contract pass seeds symbolic loans even for by-value aggregates.
        // The regular pass omits these symbolic origins.
        if !trace.checking_contract {
            return Ok(());
        }
        let mut pending: Vec<_> = ids.iter().copied().collect();
        let mut seen = Origins::new();
        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            let loan = &trace.loans[id];
            if !loan.may_parents.is_empty() {
                pending.extend(&loan.may_parents);
                continue;
            }
            let Some((input, _)) = trace.inputs.get(&id) else {
                return Err(error);
            };
            let (ReturnOrigin::Direct(source) | ReturnOrigin::Stored(source, _)) = input.origin;
            if !edges.contains(&(source, target)) {
                return Err(error);
            }
        }
        Ok(())
    }
}
