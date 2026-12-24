use super::*;
use crate::ast::types::callable::operator_target;
use crate::diagnostic::error::{CompileError, IllegalUseError};

#[cfg(test)]
mod tests;

impl Context<'_> {
    fn invalid_member(&mut self, span: Span) -> Ty {
        self.c.submit_error(
            CompileError::IllegalUse(IllegalUseError::MemberAccessViolation),
            span,
        );
        None
    }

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
            {
                if self.generic(*index).is_some() {
                    if !self.summary(*index).is_some_and(Summary::integer) {
                        self.error(span,"An array or reference index requires an integer in every capability branch");
                        return None;
                    }
                } else {
                    let projected =
                        mlc_type::projection::index_projection(owner, *index, false, self.s);
                    if projected.is_none() {
                        self.error(
                            span,
                            "Indexing requires an array or reference and an integer index",
                        );
                    }
                    return projected.map(|projection| projection.ty);
                }
            }
            // The index is unknown or proved integral. Its width and sign do
            // not affect the native projection's element type.
            let projected = mlc_type::projection::indexed_element(owner, false, self.s);
            if projected.is_none() {
                self.error(span, "Indexing requires an array or reference");
            }
            return projected.map(|p| p.ty);
        }
        let Some((index, generic)) = operator_target(owner, op.clone(), self.s) else {
            // A writable receiver may select IndexMut during specialization.
            if *op == Operator::Index
                && operator_target(owner, Operator::IndexMut, self.s).is_some()
            {
                return None;
            }
            self.error(
                span,
                format!("No unambiguous overload for `{op:?}` on this type"),
            );
            return None;
        };
        if let [Some(rhs)] = args
            && !rhs.is_empty()
            && *op != Operator::Index
        {
            // Concrete overloads use the same Unit on both sides. For an
            // open application compare only the known template identities.
            let mismatch = if !owner.is_generic(self.s) && !rhs.is_generic(self.s) {
                !owner.type_check(false, rhs, self.s)
            } else if let (Some(left), Some(right)) = (
                crate::infer::application(owner, self.s),
                crate::infer::application(*rhs, self.s),
            ) {
                left != right
            } else {
                rhs.is_base(self.s)
            };
            if mismatch {
                self.error(
                    span,
                    "Overloaded operators require both operands to have the same Unit type",
                );
                return None;
            }
        }
        let result = self.known_method(owner, index, generic, args, span)?;
        if *op == Operator::Dereference && !result.is_empty() && result.is_ref(self.s) {
            return result.deref(self.s);
        }
        Some(result)
    }

    pub(super) fn field_on(
        &mut self,
        owner: TypeIndex,
        name: &str,
        receiver: bool,
        span: Span,
    ) -> Ty {
        if owner.is_empty() {
            return None;
        }
        let owner = self.callable_result(owner, span).unwrap_or(owner);
        match self.s.get_type(owner).unqualified(self.s) {
            CompileType::Generic(id) => {
                let parameter = self.s.get_generic(*id);
                if !parameter.type_pack {
                    self.error(
                        span,
                        format!("Cannot access field `{name}` on an opaque type parameter"),
                    );
                }
                None
            }
            CompileType::Unit(u) if u.application.as_ref().is_some_and(|a| !a.concrete) => {
                let app = u.application.as_ref().unwrap();
                let def = self.s.get_generic_unit(app.template);
                if name
                    .strip_prefix('_')
                    .is_some_and(|suffix| suffix.parse::<usize>().is_ok())
                    && app.arguments.iter().any(|t| {
                        self.generic(*t)
                            .is_some_and(|id| self.s.get_generic(id).type_pack)
                    })
                {
                    self.error(span, "A tuple of unknown length requires static for");
                    return None;
                }
                let Some(m) = def.get_member(name).filter(|m| receiver || m.public) else {
                    return self.invalid_member(span);
                };
                let mut ty = m.member_type;
                if ty.is_generic(self.s) {
                    let bindings = self.application_bindings(owner)?;
                    ty = super::substitute(
                        self.c,
                        ty,
                        &bindings,
                        self.s,
                        &Default::default(),
                        span,
                    )?;
                }
                if self.s.get_type(owner).is_immutable() && !ty.is_empty() {
                    ty = ty.with_immutability(true, self.s);
                }
                Some(ty)
            }
            _ => match mlc_expression::projection::member_projection(
                owner, false, name, false, receiver, self.s,
            ) {
                Ok((_, projection)) => Some(projection.ty),
                Err(_) => self.invalid_member(span),
            },
        }
    }
}
