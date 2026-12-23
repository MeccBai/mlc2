//! Check direct calls in the declaring module, without claiming an instance.
//! Keep unknown projections and spreads symbolic until the instance is bound.
use super::*;
use crate::ast::{
    builtins,
    symbols::{PathSymbol, resolver},
    types::pack,
};
use crate::diagnostic::error::{CompileError, IllegalUseError, ResolveError};
use crate::infer::{Bindings, generics::infer};

impl Verifier<'_> {
    pub(super) fn path(&mut self, path: &TempPath, span: Span) -> Ty {
        match self.s.resolve_path(self.c, path, None) {
            Some(PathSymbol::Variable(v)) => (!v.var_type.is_empty()).then_some(v.var_type),
            Some(PathSymbol::EnumValue(value)) => Some(value.enum_type),
            Some(PathSymbol::Function { .. } | PathSymbol::Interface { .. }) => None,
            _ if self.dependent_path(path) => None,
            _ => {
                self.c
                    .submit_error(CompileError::Resolve(ResolveError::UnknownVariable), span);
                None
            }
        }
    }

    fn dependent_path(&self, path: &TempPath) -> bool {
        let Some(root) = path.segments.first() else {
            return false;
        };
        path.segments.len() > 1 && self.types.contains_key(root)
    }

    pub(super) fn call(
        &mut self,
        callee: &TempCallee,
        args: &[Spanned<TempExpr>],
        span: Span,
    ) -> Ty {
        let (path, explicit) = match callee {
            TempCallee::Expr(expr) => match &expr.0 {
                TempExpr::Path(path) => (path, None),
                _ => {
                    let ty = self.expr(expr, false);
                    let actual = self.args(args);
                    return self.indirect_call(ty, &actual, span);
                }
            },
            TempCallee::GenericPath { path, args } | TempCallee::PartialPath { path, args } => {
                (path, Some(args.as_slice()))
            }
            TempCallee::Associated { owner, name } => {
                let actual = self.args(args);
                return self.associated_call(&owner.0, name, &actual, span);
            }
        };
        if path.segments == ["function_get"] {
            if let [(TempExpr::Path(target), at)] = args
                && self.s.resolve_path(self.c, target, None).is_none()
            {
                self.c
                    .submit_error(CompileError::Resolve(ResolveError::UnknownFunction), *at);
            }
            return None;
        }
        let actual = self.args(args);
        // Tuple spreads are lowered by the macro expander before GIR binding.
        // Inputs have been visited, but the number of values is type-dependent.
        if path.segments == ["$tuple_args"] {
            return Some(TypeIndex::empty());
        }
        if path.segments == ["function_call"] {
            let (fun, rest) = actual.split_first()?;
            return self.indirect_call(*fun, rest, span);
        }
        if let Some((kind, bits, signed, _)) = builtins::numeric_constant(&path.segments) {
            if !actual.is_empty() {
                self.c.submit_error(
                    CompileError::IllegalUse(IllegalUseError::ArgumentCountMismatch),
                    span,
                );
            }
            return Some(self.s.get_base(kind, bits, signed));
        }
        if (path.segments.len() == 1 || path.segments.first().is_some_and(|s| s == "str"))
            && let Some(builtin) = builtins::lookup(&path.segments.join("::"))
        {
            return match builtin.kind {
                builtins::Builtin::Cast => explicit
                    .and_then(|a| a.first())
                    .and_then(|(t, _)| self.resolve(t)),
                _ => None,
            };
        }
        let symbol = self.s.resolve_path(self.c, path, None);
        match symbol {
            Some(PathSymbol::Variable(v)) => self.indirect_call(Some(v.var_type), &actual, span),
            Some(PathSymbol::Function { index, generic }) => {
                let f = self.s.get_function(index, generic);
                if f.builtin().is_some() || f.const_signature.is_some() {
                    return None;
                }
                let f = f.clone();
                let mut bindings = Bindings::new();
                if let Some(tys) = explicit {
                    if !pack::trailing(&f.generics, &f.generic_map, self.s)
                        && tys.len() != f.generics.len()
                        && !matches!(callee, TempCallee::PartialPath { .. })
                    {
                        self.c.submit_error(
                            CompileError::IllegalUse(IllegalUseError::GenericCountMismatch),
                            span,
                        );
                        return None;
                    }
                    for (name, (ty, _)) in f.generics.iter().zip(tys) {
                        if self.s.get_generic(f.generic_map[name]).type_pack {
                            // A forwarded pack has no fixed width yet. Let sequence
                            // inference bind it as a pack, never as a single type.
                            break;
                        }
                        if let Some(t) = self.resolve(ty) {
                            bindings.insert(f.generic_map[name], t);
                        }
                    }
                }
                self.signature_call(
                    &f.params,
                    f.environment,
                    &f.generic_map,
                    f.ret_type,
                    bindings,
                    &actual,
                    span,
                )
            }
            Some(PathSymbol::Interface { index, generic }) => {
                let m = self.s.get_interface(index, generic).clone();
                if m.receiver.present() || !m.const_generics.is_empty() {
                    return None;
                }
                self.signature_call(
                    &m.params,
                    m.environment,
                    &m.generic_map,
                    m.ret_type,
                    Bindings::new(),
                    &actual,
                    span,
                )
            }
            _ if self.dependent_path(path) => {
                let [owner, name] = path.segments.as_slice() else {
                    return None;
                };
                self.method(self.types[owner], name, &actual, span)
            }
            _ => {
                self.c
                    .submit_error(CompileError::Resolve(ResolveError::UnknownFunction), span);
                None
            }
        }
    }

    fn associated_call(&mut self, owner: &TempType, name: &str, actual: &[Ty], span: Span) -> Ty {
        if let Some(ty) = self.resolve(owner) {
            return self.method(ty, name, actual, span);
        }
        // The owner of Box<T>::new need not be instantiated to recover T.
        let TempType::Generic { base, args } = owner else {
            return None;
        };
        let template = resolver::generic_unit(self.c, &base.segments.join("::"), self.s)?;
        if !self.s.get_generic_unit(template).const_generics.is_empty() {
            return None;
        }
        let Some(index) = self.s.generic_associated(template, name) else {
            self.c
                .submit_error(CompileError::Resolve(ResolveError::UnknownInterface), span);
            return None;
        };
        let method = self.s.get_interface(index, true).clone();
        if method.owner.is_empty() || method.receiver.present() {
            return None;
        }
        let CompileType::Unit(unit) = self.s.get_type(method.owner).unqualified(self.s) else {
            return None;
        };
        let patterns = unit.application.as_ref()?.arguments.clone();
        let mut bindings = Bindings::new();
        for (&pattern, (arg, _)) in patterns.iter().zip(args) {
            if let Some(id) = self.generic(pattern)
                && let Some(t) = self.resolve(arg)
            {
                bindings.insert(id, t);
            }
        }
        self.signature_call(
            &method.params,
            method.environment,
            &method.generic_map,
            method.ret_type,
            bindings,
            actual,
            span,
        )
    }

    pub(super) fn indirect_call(&mut self, ty: Ty, actual: &[Ty], span: Span) -> Ty {
        let ty = ty.filter(|t| !t.is_empty())?;
        if let CompileType::Function(f) = self.s.get_type(ty).unqualified(self.s) {
            let f = f.clone();
            if !f.variadic && !pack::unresolved(&f.params, self.s) && !self.has_spread(actual) {
                self.arity(f.params.len(), 0, actual.len(), span);
                for (&param, &arg) in f.params.iter().zip(actual) {
                    self.compatible(Some(param), arg, span);
                }
            }
            if let Some(ret) = f.returns
                && ret.is_async(self.s)
                && (!self.sendable(ret) || actual.iter().flatten().any(|t| !self.sendable(*t)))
            {
                self.error(
                    span,
                    "A cross-thread call requires Send for arguments and result",
                );
            }
            return f.returns;
        }
        self.operator(ty, &Operator::Call, actual, span)
    }

    pub(super) fn has_spread(&self, actual: &[Ty]) -> bool {
        // An empty slot marks tuple expansion. None is an ordinary, unresolved value.
        actual
            .iter()
            .flatten()
            .any(|t| t.is_empty() || pack::parameter(*t, self.s).is_some())
    }

    pub(super) fn arity(&mut self, params: usize, environment: usize, actual: usize, span: Span) {
        if actual != params && actual + environment != params {
            self.c.submit_error(
                CompileError::IllegalUse(IllegalUseError::ArgumentCountMismatch),
                span,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn signature_call(
        &mut self,
        params: &[(TypeIndex, String)],
        environment: usize,
        names: &HashMap<String, GenericIndex>,
        ret: Ty,
        mut bindings: Bindings,
        actual: &[Ty],
        span: Span,
    ) -> Ty {
        let spread = self.has_spread(actual);
        let fixed = params
            .iter()
            .take_while(|(ty, name)| {
                !ty.is_empty() && name != "..." && pack::parameter(*ty, self.s).is_none()
            })
            .count();
        if !spread && fixed == params.len() {
            self.arity(fixed, environment, actual.len(), span);
        }
        if !spread {
            for ((expected, _), &arg) in params.iter().take(fixed).zip(actual) {
                let Some(found) = arg.filter(|t| !t.is_empty()) else {
                    continue;
                };
                if !expected.is_generic(self.s) {
                    self.compatible(Some(*expected), Some(found), span);
                } else if let Some(id) = self.generic(*expected)
                    && let Some(&bound) = bindings.get(&id)
                {
                    self.compatible(Some(bound), Some(found), span);
                } else if let Err(error @ IllegalUseError::GenericInferenceConflict { .. }) =
                    infer(*expected, found, &mut bindings, names, self.s)
                {
                    self.c.submit_error(CompileError::IllegalUse(error), span);
                }
            }
        }
        for (&id, &given) in &bindings {
            self.require_bound(id, given, &bindings, span);
        }
        let ty = ret.filter(|t| !t.is_empty())?;
        if ty.is_async(self.s)
            && (!self.sendable_bound(ty, &bindings)
                || actual.iter().flatten().any(|t| !self.sendable(*t)))
        {
            self.error(
                span,
                "A cross-thread call requires Send for arguments and result",
            );
        }
        if let CompileType::Ref(r) = self.s.get_type(ty).unqualified(self.s)
            && let Some(id) = self.generic(r.base)
            && bindings.contains_key(&id)
        {
            return r
                .clone()
                .instantiation(self.c, &bindings, self.s, None, span);
        }
        self.bound_type(ty, &bindings)
    }

    fn bound_type(&self, ty: TypeIndex, bindings: &Bindings) -> Ty {
        if ty.is_empty() || !ty.is_generic(self.s) {
            return Some(ty);
        }
        self.generic(ty).and_then(|id| bindings.get(&id).copied())
    }

    /// Only a guarantee can be forwarded through a second template. Do not
    /// instantiate the callee or authorize its use from an OR alternative.
    fn require_bound(
        &mut self,
        id: GenericIndex,
        given: TypeIndex,
        bindings: &Bindings,
        span: Span,
    ) {
        if given.is_empty() {
            return;
        }
        let Some(required) = &self.s.get_generic(id).bound else {
            return;
        };
        let Some(source) = self.generic(given) else {
            // An entirely concrete argument in an otherwise generic body must
            // satisfy the same contract now. Never instantiate a missing slot.
            if !given.is_generic(self.s)
                && required
                    .args
                    .iter()
                    .all(|t| t.is_empty() || !t.is_generic(self.s))
                && let Err(reason) = constraints::check(self.c, self.s, id, given, bindings, span)
            {
                self.error(span, reason);
            }
            return;
        };
        let parameter = self.s.get_generic(source);
        if parameter.type_pack {
            return;
        }
        if parameter.projection.is_some() && self.projected_summary(given).is_none() {
            return;
        }
        let decl = constraints::declaration(required.id, self.s);
        let Some(wanted) = decl.summary.as_ref() else {
            return;
        };
        let guaranteed = self
            .summary(given)
            .is_some_and(|have| have.contains(wanted));
        let arguments_match = self
            .owner_bounds
            .get(&source)
            .filter(|b| b.id == required.id)
            .or(parameter.bound.as_ref())
            .is_none_or(|bound| {
                if bound.id != required.id {
                    return true;
                }
                if !pack::unresolved(&bound.args, self.s)
                    && !pack::unresolved(&required.args, self.s)
                    && required.args.len() != bound.args.len()
                {
                    return false;
                }
                required
                    .args
                    .iter()
                    .zip(&bound.args)
                    .all(|(&pattern, &actual)| {
                        self.bound_type(pattern, bindings).is_none_or(|expected| {
                            if expected.is_empty() || actual.is_empty() {
                                return expected == actual;
                            }
                            expected.same_argument(actual, self.s)
                        })
                    })
            });
        if let Some(method) = wanted.invocation("", Some(&Operator::Call))
            && let Some(bound) = self.invocation_bound(given, "", Some(&Operator::Call))
            && bound.id != required.id
            && let Some(args) = required
                .args
                .iter()
                .map(|&t| self.bound_type(t, bindings))
                .collect::<Option<Vec<_>>>()
        {
            // Retain all other predicates and source-slot checks. Only a standalone,
            // unmarked Call requirement can be proven solely by its bound signature.
            let unmarked = |bound: &constraints::Bound| {
                bound.receiver_slot.is_none()
                    && bound
                        .syntax
                        .iter()
                        .all(|(ty, _)| ty.slot_marks().is_empty())
            };
            let no_slots = |m: &crate::ast::capability::Method| {
                let sig = &m.signature;
                sig.receiver_slot.is_none()
                    && sig
                        .params
                        .iter()
                        .filter_map(|p| p.ty.as_ref())
                        .chain(sig.return_type.as_ref())
                        .all(|(ty, _)| ty.slot_marks().is_empty())
            };
            let standalone = wanted.may.len() == 1
                && unmarked(required)
                && unmarked(bound)
                && no_slots(&method)
                && self
                    .summary(given)
                    .and_then(|s| s.invocation("", Some(&Operator::Call)))
                    .is_some_and(|m| no_slots(&m));
            let name = decl.syntax.name.clone();
            if let Some(matches) = self.call_signature_matches(given, &method, args, span) {
                if !matches || !(guaranteed || standalone) {
                    self.error(span, format!("Generic argument must satisfy `{name}`"));
                }
            } else if !guaranteed && !self.c.is_poisoned() {
                self.error(span, format!("Generic argument must satisfy `{name}`"));
            }
            return;
        }
        if !guaranteed || !arguments_match {
            self.error(
                span,
                format!("Generic argument must satisfy `{}`", decl.syntax.name),
            );
        }
    }
}

#[cfg(test)]
mod tests;
