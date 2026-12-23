//! Read-only structural information shared by layout and type predicates.
use crate::{Model, UnionType, UnitMember};

pub struct UnitView<'a, M: Model> {
    pub name: &'a str,
    pub members: &'a [UnitMember<M::TypeIndex>],
    pub variant: Option<&'a UnionType<M>>,
    pub generic: bool,
    /// Includes implicit cleanup of nested owned fields.
    pub needs_drop: bool,
    /// Only an explicit resource declaration can be named in res<...>.
    pub resource_policy: bool,
    pub no_send: bool,
    pub atomic: bool,
}

impl<'a, M: Model> UnitView<'a, M> {
    pub fn any_field(&self, mut visit: impl FnMut(M::TypeIndex) -> bool) -> bool {
        if let Some(v) = self.variant {
            v.candidates.iter().copied().any(visit)
        } else {
            self.members.iter().any(|m| visit(m.member_type))
        }
    }
}
