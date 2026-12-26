//! Abstract member access uses guaranteed interface signatures only. A target
//! may still choose a different concrete implementation in each instance.
use super::calls::CallPlan;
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
    // Only the declared Call signature supplies evidence about return_of<F>.
    // In particular a self-projected result is opaque, not another F.
    pub(super) fn callable_result(&mut self, ty: TypeIndex, span: Span) -> Ty {
        let mut current = ty;
        let mut visited = std::collections::HashSet::new();
        while let Some(id) = self.generic(current) {
            let Some(projection) = self.s.get_generic(id).projection.as_ref() else {
                break;
            };
            let Some(owner) = projection.callable_owner() else {
                break;
            };
            if projection.args {
                break;
            }
            if !visited.insert(id) {
                return None;
            }
            let op = Some(&Operator::Call);
            self.summary(owner)?.invocation("", op)?;
            current = self.requirement(owner, "", op, span)?.result?;
        }
        (current != ty).then_some(current)
    }

    pub(super) fn projected_summary(&self, t: TypeIndex) -> Option<&Summary> {
        let projection = self.s.get_generic(self.generic(t)?).projection.as_ref()?;
        if !projection.args
            && let Some(owner) = projection.callable_owner()
        {
            return self.summary(owner)?.call_result();
        }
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
        candidate.is_some_and(|(index, generic)| {
            self.s
                .get_interface(index, generic)
                .receiver_kind(self.s)
                .owned()
        })
    }

    pub(super) fn known_method(
        &mut self,
        owner: TypeIndex,
        index: InterfaceIndex,
        generic: bool,
        args: &[Ty],
        span: Span,
    ) -> Ty {
        let plan = self.plan_known(owner, index, generic)?;
        self.finish_call(plan, &[], args, span)
    }

    fn plan_known(
        &mut self,
        owner: TypeIndex,
        index: InterfaceIndex,
        generic: bool,
    ) -> Option<CallPlan> {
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
        Some(CallPlan::Direct {
            params: method.explicit_params().to_vec(),
            environment: method.environment,
            names: method.generic_map,
            result: method.ret_type,
            bindings,
            hints: Bindings::new(),
        })
    }

    pub(super) fn method(&mut self, owner: TypeIndex, name: &str, args: &[Ty], span: Span) -> Ty {
        let plan = self.plan_method(owner, name, args.len(), false, span)?;
        self.finish_call(plan, &[], args, span)
    }

    pub(super) fn plan_method(
        &mut self,
        owner: TypeIndex,
        name: &str,
        count: usize,
        receiver: bool,
        span: Span,
    ) -> Option<CallPlan> {
        if owner.is_empty() {
            return None;
        }
        let owner = self.callable_result(owner, span).unwrap_or(owner);
        if self.generic(owner).is_some() {
            let sig = self.requirement(owner, name, None, span)?;
            return Some(CallPlan::Requirement(sig));
        }
        use crate::diagnostic::error::{CompileError, IllegalUseError};
        use mlc_expression::interface::{Member, member};
        // A pending application keeps its fields on its declaration. Callable
        // fields shadow methods just as they do in the concrete resolver.
        let template_field = matches!(self.s.get_type(owner).unqualified(self.s),CompileType::Unit(u)
           if u.application.as_ref().is_some_and(|a| !a.concrete && self.s.get_generic_unit(a.template).get_member(name).is_some()));
        let member = if template_field {
            Some(Member::Field)
        } else {
            member::<crate::ast::types::CompilerTypes>(self.s, owner, name, false, false, count)
        };
        match member {
            None => {
                self.arity_error(span);
                return None;
            }
            Some(Member::EnumValue(ty)) => return Some(CallPlan::Value(Some(ty))),
            Some(Member::FirstByte) => {
                return Some(CallPlan::Value(Some(self.s.get_base(
                    DataType::Integer,
                    8,
                    false,
                ))));
            }
            Some(Member::Field) => {
                let field = self.field_on(owner, name, receiver, span);
                return Some(CallPlan::Indirect(field?));
            }
            Some(Member::Method) => {}
        }
        let owner = owner.unqualified_index(self.s);
        if let Some((index, generic)) = resolver::associated_candidate(owner, name, self.s) {
            if !resolver::interface_accessible(self.c, self.s, index, generic, receiver) {
                self.c.submit_error(
                    CompileError::IllegalUse(IllegalUseError::MemberAccessViolation),
                    span,
                );
                return None;
            }
            return self.plan_known(owner, index, generic);
        }
        let error = resolver::missing_method(self.c, self.s, owner, name, receiver);
        self.c.submit_error(CompileError::Resolve(error), span);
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
        let owner = self.callable_result(owner, span).unwrap_or(owner);
        let boolean = self.s.get_base(DataType::Boolean, 8, false);
        let numeric = |ty: TypeIndex| {
            ty.is_integer(self.s)
                || ty.is_float(self.s)
                || self.summary(ty).is_some_and(Summary::numeric)
        };
        if (op.is_comparison()
            || matches!(
                op,
                Operator::Add
                    | Operator::Subtract
                    | Operator::Multiply
                    | Operator::Divide
                    | Operator::Remainder
                    | Operator::Negate
            ))
            && numeric(owner)
        {
            if let [Some(rhs)] = args
                && !rhs.is_empty()
            {
                if !numeric(*rhs) {
                    self.error(span, "A numeric operator requires a numeric operand");
                    return None;
                }
                if !op.is_comparison()
                    && self.generic(owner).is_none()
                    && self.generic(*rhs).is_some()
                {
                    // Native integer promotion is value-sensitive. Only the
                    // specialization knows whether the left side is constant.
                    return None;
                }
            }
            return Some(if op.is_comparison() { boolean } else { owner });
        }
        if self.generic(owner).is_some() {
            let summary = self.summary(owner);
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
            let Some((index, generic)) = crate::ast::linear::build::call_target(owner, self.s)
            else {
                self.error(span, "This value is not callable");
                return None;
            };
            return self.known_method(owner, index, generic, args, span);
        }
        if matches!(op, Operator::Index | Operator::Dereference) {
            if crate::ast::dispatch::pointer(owner, self.s).is_some() {
                return None;
            }
            return self.project_operator(owner, op, args, span);
        }
        if crate::ast::attribute::validate::unit_origin(owner, self.s).is_some() {
            return self.project_operator(owner, op, args, span);
        }
        if op.is_comparison() || op.is_logical() {
            return Some(boolean);
        }
        owner.is_base(self.s).then_some(owner)
    }
}
