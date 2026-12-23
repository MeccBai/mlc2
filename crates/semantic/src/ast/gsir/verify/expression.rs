use super::*;

#[cfg(test)]
mod tests;

impl Context<'_> {
    pub(super) fn project_operator(
        &mut self,
        owner: TypeIndex,
        op: &Operator,
        args: &[Ty],
        span: Span,
    ) -> Ty {
        if *op == Operator::Index && !owner.is_unit(self.s) {
            if let [Some(index)] = args
                && !index.is_empty()
                && !index.is_generic(self.s)
            {
                return mlc_type::projection::index_projection(owner, *index, false, self.s)
                    .map(|projection| projection.ty);
            }
            // The element type is known even if the index needs specialization.
            return match self.s.get_type(owner).unqualified(self.s) {
                CompileType::List(list) => Some(list.element_type),
                CompileType::Ref(_) => owner.deref(self.s),
                _ => None,
            };
        }
        let (index, generic) =
            crate::ast::types::callable::operator_target(owner, op.clone(), self.s)?;
        let result = self.known_method(owner, index, generic, args, span)?;
        if *op == Operator::Dereference && !result.is_empty() && result.is_ref(self.s) {
            return result.deref(self.s);
        }
        Some(result)
    }
    pub(super) fn field(&mut self, owner: TypeIndex, name: &str, span: Span) -> Ty {
        if owner.is_empty() {
            return None;
        }
        match self.s.get_type(owner).unqualified(self.s) {
            CompileType::Generic(id) => {
                if self.s.get_generic(*id).projection.is_none() {
                    self.error(
                        span,
                        format!("Cannot access field `{name}` on an opaque type parameter"),
                    );
                }
                None
            }
            CompileType::Unit(u) => {
                if let Some(m) = u.get_member(name) {
                    return Some(m.member_type);
                }
                if let Some(app) = &u.application {
                    let def = self.s.get_generic_unit(app.template);
                    if let Some(m) = def.get_member(name) {
                        let ty = m.member_type;
                        if !ty.is_generic(self.s) {
                            return Some(ty);
                        }
                        let bindings = self.application_bindings(owner)?;
                        return super::substitute(
                            self.c,
                            ty,
                            &bindings,
                            self.s,
                            &Default::default(),
                            span,
                        );
                    }
                    if app.arguments.iter().any(|t| {
                        self.generic(*t)
                            .is_some_and(|id| self.s.get_generic(id).type_pack)
                    }) && name.starts_with('_')
                    {
                        self.error(span, "A tuple of unknown length requires static for");
                    }
                }
                None
            }
            _ => None,
        }
    }
}
