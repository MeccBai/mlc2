use super::*;

impl EirPlanner<'_> {
    pub(super) fn projection(&self, access: &Access, span: Span) -> Option<OperandSource> {
        let projection = access.projection();
        Some(match access {
            Access::Member { base, field, .. } => {
                let base = self.atom(base)?;
                OperandSource::Member {
                    base: Box::new(base),
                    owner: projection.owner,
                    member_type: projection.ty,
                    through_ref: projection.through_ref,
                    writable: projection.writable,
                    field: *field,
                    span,
                }
            }
            Access::Index { base, index, .. } => {
                let base = self.operand(base, None)?;
                let index = self.operand(index, None)?;
                OperandSource::Index {
                    base: Box::new(base.source),
                    owner: projection.owner,
                    element_type: projection.ty,
                    through_ref: projection.through_ref,
                    writable: projection.writable,
                    index: Box::new(index),
                    span,
                }
            }
        })
    }
}
