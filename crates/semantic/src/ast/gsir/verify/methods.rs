//! Abstract member access uses guaranteed interface signatures only. A target
//! may still choose a different concrete implementation in each instance.
use super::*;
use crate::ast::{arena::InterfaceIndex, symbols::resolver, types::pack};
use crate::infer::{Bindings, generics::infer};

mod signature;
#[cfg(test)]
pub(super) mod tests;

type Signature = mlc_gsir::verify::Signature<TypeIndex>;

impl Properties for Context<'_> {
    fn concrete_property(&self, property: Property, ty: TypeIndex) -> bool {
        match property {
            Property::Send => ty.non_send_resource(self.s).is_none(),
            Property::Copy => !ty.has_res(self.s),
        }
    }

    fn abstract_template(
        &self,
        ty: TypeIndex,
    ) -> Option<
        Template<impl Iterator<Item = (GenericIndex, TypeIndex)>, impl Iterator<Item = TypeIndex>>,
    > {
        let CompileType::Unit(unit) = self.s.get_type(ty).unqualified(self.s) else {
            return None;
        };
        let app = unit.application.as_ref().filter(|a| !a.concrete)?;
        let template = self.s.get_generic_unit(app.template);
        Some(Template {
            bindings: template
                .generics
                .iter()
                .zip(&app.arguments)
                .map(move |(name, &arg)| (template.generic_map[name], arg)),
            members: template.members.iter().map(|m| m.member_type).chain(
                template
                    .variant
                    .iter()
                    .flat_map(|v| v.candidates.iter().copied()),
            ),
            no_send: template
                .resource
                .as_ref()
                .is_some_and(|p| p.declaration.no_send),
        })
    }
}

impl Context<'_> {
    pub(super) fn projected_summary(&self, t: TypeIndex) -> Option<&Summary> {
        let projection = self.s.get_generic(self.generic(t)?).projection.as_ref()?;
        let (owner, member) = projection.associated_owner()?;
        self.summary(owner)?.projected(member)
    }

    pub(super) fn consuming(&self, owner: TypeIndex, name: &str) -> bool {
        if owner.is_empty() {
            return false;
        }
        if let Some(summary) = self.summary(owner) {
            return summary
                .invocation(name, name.is_empty().then_some(&Operator::Call))
                .is_some_and(|m| m.signature.receiver.owned());
        }
        let candidate = if name.is_empty() {
            crate::ast::linear::build::call_target(owner, self.s)
        } else {
            resolver::associated_candidate(owner, name, self.s)
        };
        candidate
            .is_some_and(|(index, generic)| self.s.get_interface(index, generic).receiver.owned())
    }

    pub(super) fn known_method(
        &mut self,
        owner: TypeIndex,
        index: InterfaceIndex,
        generic: bool,
        args: &[Ty],
        span: Span,
    ) -> Ty {
        let method = self.s.get_interface(index, generic).clone();
        let mut bindings = Bindings::new();
        if generic
            && infer(
                method.owner,
                owner,
                &mut bindings,
                &method.generic_map,
                self.s,
            )
            .is_err()
        {
            return None;
        }
        self.signature_call(
            &method.params,
            method.environment,
            &method.generic_map,
            method.ret_type,
            bindings,
            args,
            span,
        )
    }

    pub(super) fn method(&mut self, owner: TypeIndex, name: &str, args: &[Ty], span: Span) -> Ty {
        if owner.is_empty() {
            return None;
        }
        if self.generic(owner).is_some() {
            let sig = self.requirement(owner, name, None, span)?;
            return self.apply_requirement(sig, None, args, span);
        }
        if let Some((index, generic)) = resolver::associated_candidate(owner, name, self.s) {
            return self.known_method(owner, index, generic, args, span);
        }
        if let CompileType::Unit(unit) = self.s.get_type(owner).unqualified(self.s) {
            // A declared field may still have an unresolved callable type.
            let declaration = unit
                .application
                .as_ref()
                .filter(|app| !app.concrete)
                .map_or(unit, |app| self.s.get_generic_unit(app.template));
            if declaration.get_member(name).is_some() {
                let field = self.field(owner, name, span);
                return self.indirect_call(field, args, span);
            }
            use crate::diagnostic::error::{CompileError, ResolveError};
            self.c
                .submit_error(CompileError::Resolve(ResolveError::UnknownInterface), span);
        }
        None
    }

    pub(super) fn operator(
        &mut self,
        owner: TypeIndex,
        op: &Operator,
        args: &[Ty],
        span: Span,
    ) -> Ty {
        if owner.is_empty() {
            return None;
        }
        let boolean = self.s.get_base(DataType::Boolean, 8, false);
        if self.generic(owner).is_some() {
            let summary = self.summary(owner);
            if summary.is_some_and(Summary::numeric)
                && (op.is_comparison()
                    || matches!(
                        op,
                        Operator::Add
                            | Operator::Subtract
                            | Operator::Multiply
                            | Operator::Divide
                            | Operator::Remainder
                            | Operator::Negate
                    ))
            {
                if let Some(Some(rhs)) = args.first()
                    && !rhs.is_empty()
                    && *rhs != owner
                    && !(rhs.is_integer(self.s)
                        || rhs.is_float(self.s)
                        || self.summary(*rhs).is_some_and(Summary::numeric))
                {
                    self.error(span, "A numeric operator requires a numeric operand");
                }
                return Some(if op.is_comparison() { boolean } else { owner });
            }
            if *op == Operator::Dereference && summary.is_some_and(|s| s.predicate("is_ref")) {
                return None;
            }
            let signature = self.requirement(owner, "", Some(op), span)?;
            return self.apply_requirement(signature, Some(op), args, span);
        }
        if op.is_call() {
            if matches!(
                self.s.get_type(owner).unqualified(self.s),
                CompileType::Function(_)
            ) {
                return self.indirect_call(Some(owner), args, span);
            }
            let (index, generic) = crate::ast::linear::build::call_target(owner, self.s)?;
            return self.known_method(owner, index, generic, args, span);
        }
        if op.is_comparison() || op.is_logical() {
            return Some(boolean);
        }
        if matches!(op, Operator::Index | Operator::Dereference) {
            return self.project_operator(owner, op, args, span);
        }
        owner.is_base(self.s).then_some(owner)
    }
}
