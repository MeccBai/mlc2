//! Abstract member access uses guaranteed interface signatures only. A target
//! may still choose a different concrete implementation in each instance.
use super::*;
use crate::ast::{arena::InterfaceIndex, symbols::resolver, types::pack};
use crate::infer::{Bindings, generics::infer};

mod signature;
#[cfg(test)]
mod tests;

struct Signature {
    params: Vec<TypeIndex>,
    env: usize,
    result: Ty,
}

#[derive(Clone, Copy, PartialEq)]
enum Property {
    Copy,
    Send,
}

impl Verifier<'_> {
    pub(super) fn projected_summary(&self, t: TypeIndex) -> Option<&Summary> {
        let projection = self.s.get_generic(self.generic(t)?).projection.as_ref()?;
        let (owner, member) = projection.associated_owner()?;
        self.summary(owner)?.projected(member)
    }

    pub(super) fn sendable(&self, ty: TypeIndex) -> bool {
        self.property(Property::Send, ty, &HashMap::new(), &mut HashSet::new())
    }

    pub(super) fn sendable_bound(&self, ty: TypeIndex, bindings: &Bindings) -> bool {
        let properties = bindings
            .iter()
            .map(|(&id, &t)| (id, self.sendable(t)))
            .collect();
        self.property(Property::Send, ty, &properties, &mut HashSet::new())
    }

    pub(super) fn copyable(&self, ty: TypeIndex) -> bool {
        self.property(Property::Copy, ty, &HashMap::new(), &mut HashSet::new())
    }
    fn property(
        &self,
        property: Property,
        ty: TypeIndex,
        params: &HashMap<GenericIndex, bool>,
        active: &mut HashSet<TypeIndex>,
    ) -> bool {
        if ty.is_empty() {
            return true;
        }
        if !active.insert(ty) {
            return false;
        }
        let result = match self.s.get_type(ty).unqualified(self.s) {
            CompileType::Generic(id) => params.get(id).copied().unwrap_or_else(|| {
                self.summary(ty).is_some_and(|summary| match property {
                    Property::Copy => summary.copyable(),
                    Property::Send => summary.sendable(),
                })
            }),
            CompileType::Ref(r) if property == Property::Send => {
                self.property(property, r.base, params, active)
            }
            CompileType::List(l) => self.property(property, l.element_type, params, active),
            CompileType::TypePack(ts) => ts
                .iter()
                .all(|&t| self.property(property, t, params, active)),
            CompileType::Unit(unit) if unit.application.as_ref().is_some_and(|a| !a.concrete) => {
                let app = unit.application.as_ref().unwrap();
                let template = self.s.get_generic_unit(app.template);
                let bindings = template
                    .generics
                    .iter()
                    .zip(&app.arguments)
                    .map(|(name, &arg)| {
                        (
                            template.generic_map[name],
                            self.property(property, arg, params, active),
                        )
                    })
                    .collect();
                !(property == Property::Send
                    && template
                        .resource
                        .as_ref()
                        .is_some_and(|p| p.declaration.no_send))
                    && template
                        .members
                        .iter()
                        .map(|m| m.member_type)
                        .chain(
                            template
                                .variant
                                .iter()
                                .flat_map(|v| v.candidates.iter().copied()),
                        )
                        .all(|member| self.property(property, member, &bindings, active))
            }
            _ if property == Property::Send => ty.non_send_resource(self.s).is_none(),
            _ => !ty.has_res(self.s),
        };
        active.remove(&ty);
        result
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

    fn known_method(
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
        if owner.is_unit(self.s) {
            let field = self.field(owner, name, span);
            return self.indirect_call(field, args, span);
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
        if *op == Operator::Index
            && let CompileType::List(l) = self.s.get_type(owner).unqualified(self.s)
        {
            return Some(l.element_type);
        }
        owner.is_base(self.s).then_some(owner)
    }

    fn apply_requirement(
        &mut self,
        sig: Signature,
        op: Option<&Operator>,
        args: &[Ty],
        span: Span,
    ) -> Ty {
        if !pack::unresolved(&sig.params, self.s) && !self.has_spread(args) {
            self.arity(sig.params.len(), sig.env, args.len(), span);
            for (&expected, &actual) in sig.params.iter().zip(args) {
                let Some(actual) = actual.filter(|t| !t.is_empty()) else {
                    continue;
                };
                if expected.is_empty() {
                    continue;
                }
                let expected = if op.is_some_and(|o| !o.is_call())
                    && expected.is_ref(self.s)
                    && !actual.is_ref(self.s)
                {
                    expected.deref(self.s)?
                } else {
                    expected
                };
                self.compatible(Some(expected), Some(actual), span);
            }
        }
        if op == Some(&Operator::Dereference) && sig.result.is_some_and(|t| t.is_ref(self.s)) {
            return sig.result?.deref(self.s);
        }
        sig.result
    }
}
