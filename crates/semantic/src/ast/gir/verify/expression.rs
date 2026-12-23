use super::*;
impl Context<'_> {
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
                if let Some(m) = u.members.iter().find(|m| m.name == name) {
                    return Some(m.member_type);
                }
                if let Some(app) = &u.application {
                    let def = self.s.get_generic_unit(app.template);
                    if let Some(m) = def.members.iter().find(|m| m.name == name) {
                        if let Some(id) = self.generic(m.member_type) {
                            let pos = def
                                .generics
                                .iter()
                                .position(|n| def.generic_map.get(n) == Some(&id))?;
                            return app.arguments.get(pos).copied();
                        }
                        let ty = m.member_type;
                        if !ty.is_generic(self.s) {
                            return Some(ty);
                        }
                        let bindings = def
                            .generics
                            .iter()
                            .zip(&app.arguments)
                            .map(|(name, &t)| (def.generic_map[name], t))
                            .collect();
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
