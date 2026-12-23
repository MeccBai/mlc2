use crate::{CompileType, Lookup, Model};
pub fn contains_atomic<M: Model>(ty: M::TypeIndex, types: &(impl Lookup<M> + ?Sized)) -> bool {
    if M::is_empty(ty) {
        return false;
    }
    match types.get_type(ty).unqualified(types) {
        CompileType::Unit(u) => {
            let view = M::unit(u);
            view.atomic || view.any_field(|t| contains_atomic::<M>(t, types))
        }
        CompileType::List(l) => contains_atomic::<M>(l.element_type, types),
        _ => false,
    }
}

/// Plain references do not propagate ownership.
pub fn has_res<M: Model>(ty: M::TypeIndex, types: &(impl Lookup<M> + ?Sized)) -> bool {
    if M::is_empty(ty) {
        return false;
    }
    match types.get_type(ty).unqualified(types) {
        CompileType::Ref(r) => r.ownership,
        CompileType::Unit(u) => M::unit(u).needs_drop,
        CompileType::List(l) => has_res::<M>(l.element_type, types),
        _ => false,
    }
}

pub fn non_send_resource<M: Model>(
    ty: M::TypeIndex,
    types: &(impl Lookup<M> + ?Sized),
) -> Option<String> {
    let mut pending = vec![ty];
    let mut seen = std::collections::HashSet::new();
    while let Some(ty) = pending.pop() {
        if M::is_empty(ty) || !seen.insert(ty) {
            continue;
        }
        match types.get_type(ty).unqualified(types) {
            CompileType::Ref(r) => pending.push(r.base),
            CompileType::List(l) => pending.push(l.element_type),
            CompileType::Unit(u) => {
                let view = M::unit(u);
                if view.no_send {
                    return Some(view.name.to_owned());
                }
                pending.extend(view.members.iter().map(|m| m.member_type));
            }
            _ => {}
        }
    }
    None
}
