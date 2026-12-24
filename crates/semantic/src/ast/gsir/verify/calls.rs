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
use mlc_builtin::{Builtin, BuiltinDefinition, invoke};
use std::collections::HashSet;

mod atomic;
mod ordinary;

/// Bound before visiting arguments. Keep hints separate from explicit bindings
/// so actual operands retain priority, just as in ordinary call inference.
pub(super) enum CallPlan {
    Builtin {
        def: &'static BuiltinDefinition,
        explicit: Vec<Ty>,
        order_type: Ty,
        result: Ty,
    },
    Direct {
        params: Vec<(TypeIndex, String)>,
        environment: usize,
        names: HashMap<String, GenericIndex>,
        result: Ty,
        bindings: Bindings,
        hints: Bindings,
    },
    Requirement(mlc_gsir::verify::Signature<TypeIndex>),
    Indirect(TypeIndex),
    FunctionCall,
    Value(Ty),
}
impl Context<'_> {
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

    fn explicit_bindings(
        &mut self,
        names: &[String],
        indices: &HashMap<String, GenericIndex>,
        args: &[Spanned<TempType>],
    ) -> Bindings {
        let mut bindings = Bindings::new();
        for (i, name) in names.iter().take(args.len()).enumerate() {
            let id = indices[name];
            let slot = self.s.get_generic(id);
            let ty = if slot.type_pack {
                // Leave plain variadic inference alone. A constrained pack has
                // a proof obligation, even when no ordinary parameter uses it.
                if slot.bound.is_none() {
                    break;
                }
                args[i..]
                    .iter()
                    .map(|(t, _)| self.resolve(t))
                    .collect::<Option<Vec<_>>>()
                    .map(|items| pack::intern(pack::expand(items, self.s), self.s))
            } else {
                self.resolve(&args[i].0)
            };
            if let Some(ty) = ty {
                bindings.insert(id, ty);
            }
        }
        bindings
    }

    pub(super) fn plan_call(
        &mut self,
        callee: &mlc_gsir::Callee,
        owner: Ty,
        receiver: bool,
        count: usize,
        expected: Ty,
        span: Span,
    ) -> Option<CallPlan> {
        use mlc_gsir::{Callee, Expr};
        let (path, explicit) = match callee {
            Callee::Expr(e) => {
                return match &e.0 {
                    Expr::Member { name, .. } => {
                        self.plan_method(owner?, name, count, receiver, span)
                    }
                    _ => Some(CallPlan::Indirect(owner?)),
                };
            }
            Callee::Associated { owner, name } => {
                return self.plan_associated(&owner.0, name, count, span);
            }
            Callee::Named(_) if owner.is_some() => return Some(CallPlan::Indirect(owner?)),
            Callee::Named((p, _)) => (p, None),
            Callee::GenericPath { path, args } | Callee::PartialPath { path, args } => {
                (path, Some(args.as_slice()))
            }
        };
        let partial = matches!(callee, Callee::PartialPath { .. });
        // Tuple spreads are lowered by the macro expander before GSIR binding.
        // Their width remains type-dependent.
        if path.segments == ["$tuple_args"] {
            return Some(CallPlan::Value(Some(TypeIndex::empty())));
        }
        if path.segments == ["function_call"] {
            return Some(CallPlan::FunctionCall);
        }
        if let Some((kind, bits, signed, _)) = builtins::numeric_constant(&path.segments) {
            if count != 0 {
                self.c.submit_error(
                    CompileError::IllegalUse(IllegalUseError::ArgumentCountMismatch),
                    span,
                );
            }
            return Some(CallPlan::Value(Some(self.s.get_base(kind, bits, signed))));
        }
        let symbol = self.s.resolve_path(self.c, path, None);
        let function = match &symbol {
            Some(PathSymbol::Function { index, generic }) => {
                Some(self.s.get_function(*index, *generic))
            }
            _ => None,
        };
        if let Some(def) = mlc_builtin::call_definition(
            &path.segments,
            explicit.is_none() && matches!(symbol, Some(PathSymbol::Variable(_))),
            function.and_then(|f| f.builtin()),
        ) {
            let result = if def.kind == Builtin::Todo {
                expected
            } else {
                function.and_then(|f| f.ret_type)
            };
            let order_type = function.and_then(|f| f.params.last().map(|p| p.0));
            match invoke::form(def.kind, explicit.is_some_and(|a| !a.is_empty())) {
                // Dispatch requires a concrete table and row.
                invoke::Form::Dispatch => return Some(CallPlan::Value(None)),
                invoke::Form::Invalid => {
                    self.c.submit_error(
                        CompileError::IllegalUse(IllegalUseError::InvalidBuiltinArgument {
                            name: def.name.into(),
                        }),
                        span,
                    );
                    return None;
                }
                invoke::Form::Ordinary => {}
            }
            if def.requires_unsafe && !self.allow_unsafe {
                self.c.submit_error(
                    CompileError::IllegalUse(IllegalUseError::UnsafeRequired {
                        operation: def.name.into(),
                    }),
                    span,
                );
                return None;
            }
            let explicit = explicit
                .unwrap_or_default()
                .iter()
                .map(|(ty, _)| self.resolve(ty))
                .collect();
            return Some(CallPlan::Builtin {
                def,
                explicit,
                order_type,
                result,
            });
        }
        // Mirror route::InferredOwner: a visible template or alias must match
        // the expected application. An unrelated function always wins.
        if explicit.is_none()
            && matches!(
                symbol,
                None | Some(PathSymbol::Interface { generic: true, .. })
            )
            && let Some(target) = expected.filter(|t| !t.is_empty())
            && let Some((name, owner)) = path.segments.split_last()
            && !owner.is_empty()
            && let Some(template) = crate::infer::application(target, self.s)
            && resolver::generic_unit(self.c, &owner.join("::"), self.s) == Some(template)
        {
            return self.plan_method(target, name, count, false, span);
        }
        match symbol {
            Some(PathSymbol::Variable(v)) => Some(CallPlan::Indirect(v.var_type)),
            Some(PathSymbol::Function { index, generic }) => {
                let f = self.s.get_function(index, generic);
                if f.const_signature.is_some() {
                    return None;
                }
                let f = f.clone();
                let mut bindings = Bindings::new();
                if let Some(tys) = explicit {
                    if !pack::trailing(&f.generics, &f.generic_map, self.s)
                        && tys.len() != f.generics.len()
                        && !partial
                    {
                        self.c.submit_error(
                            CompileError::IllegalUse(IllegalUseError::GenericCountMismatch),
                            span,
                        );
                        return None;
                    }
                    bindings = self.explicit_bindings(&f.generics, &f.generic_map, tys);
                }
                let mut hints = Bindings::new();
                if generic
                    && let (Some(ret), Some(target)) = (f.ret_type, expected)
                    && !ret.is_empty()
                    && !target.is_empty()
                {
                    hints = crate::infer::result_bindings(ret, target, &f.generic_map, self.s);
                    hints.retain(|id, _| !bindings.contains_key(id));
                }
                Some(CallPlan::Direct {
                    params: f.params,
                    environment: f.environment,
                    names: f.generic_map,
                    result: f.ret_type,
                    bindings,
                    hints,
                })
            }
            Some(PathSymbol::Interface { index, generic }) => {
                let m = self.s.get_interface(index, generic).clone();
                if m.receiver.present() || !m.const_generics.is_empty() {
                    return None;
                }
                let mut bindings = Bindings::new();
                if let Some(args) = explicit {
                    bindings = self.explicit_bindings(&m.generics, &m.generic_map, args);
                }
                Some(CallPlan::Direct {
                    params: m.params,
                    environment: m.environment,
                    names: m.generic_map,
                    result: m.ret_type,
                    bindings,
                    hints: Bindings::new(),
                })
            }
            _ if self.dependent_path(path) => {
                let [owner, name] = path.segments.as_slice() else {
                    return None;
                };
                self.plan_method(self.types[owner], name, count, false, span)
            }
            _ => {
                self.c
                    .submit_error(CompileError::Resolve(ResolveError::UnknownFunction), span);
                None
            }
        }
    }

    fn plan_associated(
        &mut self,
        owner: &TempType,
        name: &str,
        count: usize,
        span: Span,
    ) -> Option<CallPlan> {
        if let Some(ty) = self.resolve(owner) {
            return self.plan_method(ty, name, count, false, span);
        }
        // Even if a dependent argument prevents resolving the entire owner,
        // the remaining owner arguments can still constrain its signature.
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
        for (&pattern, (arg, at)) in patterns.iter().zip(args) {
            if let Some(t) = self.resolve(arg).filter(|t| !t.is_empty()) {
                self.infer_argument(pattern, t, &mut bindings, &method.generic_map, *at);
            }
        }
        Some(CallPlan::Direct {
            params: method.params,
            environment: method.environment,
            names: method.generic_map,
            result: method.ret_type,
            bindings,
            hints: Bindings::new(),
        })
    }

    pub(super) fn argument_targets(&mut self, plan: &CallPlan, span: Span) -> Vec<Ty> {
        match plan {
            CallPlan::Direct {
                params,
                names,
                bindings,
                hints,
                ..
            } => {
                let mut known = bindings.clone();
                known.extend(hints);
                params
                    .iter()
                    .take_while(|(t, n)| {
                        !t.is_empty() && n != "..." && pack::parameter(*t, self.s).is_none()
                    })
                    .map(|p| p.0)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .map(|ty| {
                        if !ty.is_generic(self.s) || known.len() == names.len() {
                            self.resolve_result(ty, &known, span)
                        } else {
                            None
                        }
                    })
                    .collect()
            }
            CallPlan::Requirement(sig) => sig
                .params
                .iter()
                .copied()
                .take_while(|t| !t.is_empty() && !self.is_spread(*t))
                .map(Some)
                .collect(),
            CallPlan::Indirect(owner) if !owner.is_empty() => {
                match self.s.get_type(*owner).unqualified(self.s) {
                    CompileType::Function(f) => f
                        .params
                        .iter()
                        .copied()
                        .take_while(|t| !t.is_empty() && !self.is_spread(*t))
                        .map(Some)
                        .collect(),
                    _ => Vec::new(),
                }
            }
            _ => Vec::new(),
        }
    }

    pub(super) fn finish_call(
        &mut self,
        plan: CallPlan,
        args: &[mlc_gsir::Operand],
        actual: &[Ty],
        span: Span,
    ) -> Ty {
        match plan {
            CallPlan::Builtin {
                def,
                explicit,
                order_type,
                result,
            } => {
                if explicit
                    .iter()
                    .flatten()
                    .any(|&t| !t.is_empty() && self.is_spread(t))
                {
                    self.defer(DeferredReason::PackWidth, span);
                    return None;
                }
                let indices = self.builtin_indices(actual, def.arguments, span);
                let operand = |i: usize| match &indices {
                    Some(slots) => args.get(slots[i]?),
                    None => args.get(i),
                };
                let aligned = indices.as_ref().map(|slots| {
                    slots
                        .iter()
                        .map(|i| i.and_then(|i| actual[i]))
                        .collect::<Vec<_>>()
                });
                let actual = aligned.as_deref().unwrap_or(actual);
                if let Err(error) =
                    mlc_expression::builtin::validate_counts(def, explicit.len(), actual.len())
                {
                    self.c.submit_error(CompileError::IllegalUse(error), span);
                    return None;
                }
                match def.kind {
                    Builtin::HostOs => result,
                    Builtin::Todo if result.is_some() => result,
                    Builtin::Atomic(_) => self.check_atomic(
                        def,
                        order_type.expect("atomic order parameter"),
                        operand,
                        actual,
                        span,
                    ),
                    _ => self.check_ordinary(def, &explicit, operand, actual, span),
                }
            }
            CallPlan::Direct {
                params,
                environment,
                names,
                result,
                bindings,
                hints,
            } => self.signature_call_as(
                &params,
                environment,
                &names,
                result,
                bindings,
                actual,
                hints,
                span,
            ),
            CallPlan::Requirement(sig) => self.apply_requirement(sig, None, actual, span),
            CallPlan::Indirect(t) => self.indirect_call(Some(t), actual, span),
            CallPlan::FunctionCall => match actual.split_first() {
                Some((f, args)) => self.indirect_call(*f, args, span),
                None => {
                    self.arity_error(span);
                    None
                }
            },
            CallPlan::Value(ty) => ty,
        }
    }

    pub(super) fn indirect_call(&mut self, ty: Ty, actual: &[Ty], span: Span) -> Ty {
        let ty = ty.filter(|t| !t.is_empty())?;
        if let CompileType::Function(f) = self.s.get_type(ty).unqualified(self.s) {
            let mut f = f.clone();
            if f.variadic {
                f.params.push(TypeIndex::empty());
            }
            let types = f.params.iter().copied().map(Some);
            for (i, j) in self.argument_indices(types, 0, actual, span) {
                self.compatible(Some(f.params[j]), actual[i], span);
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

    fn bound_type(&self, ty: TypeIndex, bindings: &Bindings) -> Ty {
        if ty.is_empty() || !ty.is_generic(self.s) {
            return Some(ty);
        }
        self.generic(ty).and_then(|id| bindings.get(&id).copied())
    }

    // Missing bindings can still come from the assignment target at specialization.
    // Do not invoke concrete substitution until all inputs to the result are known.
    fn result_ready(&self, ty: TypeIndex, bindings: &Bindings) -> bool {
        if ty.is_empty() || !ty.is_generic(self.s) {
            return true;
        }
        let ready = |t: &TypeIndex| self.result_ready(*t, bindings);
        match self.s.get_type(ty).unqualified(self.s) {
            CompileType::Generic(id) => match &self.s.get_generic(*id).projection {
                Some(projection) => projection.types.iter().all(ready),
                None => bindings.contains_key(id),
            },
            CompileType::Unit(u) => u
                .application
                .as_ref()
                .is_some_and(|app| app.arguments.iter().all(ready)),
            CompileType::Ref(r) => ready(&r.base),
            CompileType::List(l) => ready(&l.element_type),
            CompileType::Function(f) => f.params.iter().chain(&f.returns).all(ready),
            _ => false,
        }
    }
}

impl Calls for Context<'_> {
    fn is_spread(&self, ty: TypeIndex) -> bool {
        pack::parameter(ty, self.s).is_some()
    }
    fn unresolved(&self, params: &[TypeIndex]) -> bool {
        pack::unresolved(params, self.s)
    }
    fn is_generic(&self, ty: TypeIndex) -> bool {
        ty.is_generic(self.s)
    }
    fn is_async(&self, ty: TypeIndex) -> bool {
        ty.is_async(self.s)
    }
    fn arity_error(&mut self, span: Span) {
        self.c.submit_error(
            CompileError::IllegalUse(IllegalUseError::ArgumentCountMismatch),
            span,
        );
    }
    fn infer_argument(
        &mut self,
        expected: TypeIndex,
        found: TypeIndex,
        bindings: &mut Bindings,
        names: &HashMap<String, GenericIndex>,
        span: Span,
    ) {
        if let Err(error @ IllegalUseError::GenericInferenceConflict { .. }) =
            infer(expected, found, bindings, names, self.s)
        {
            self.c.submit_error(CompileError::IllegalUse(error), span);
        }
    }
    fn resolve_result(&mut self, ty: TypeIndex, bindings: &Bindings, span: Span) -> Ty {
        if !ty.is_generic(self.s) {
            return Some(ty);
        }
        if !self.result_ready(ty, bindings) {
            self.defer(DeferredReason::Specialization, span);
            return None;
        }
        super::substitute(self.c, ty, bindings, self.s, &Default::default(), span)
    }

    fn complete_bindings(
        &mut self,
        names: &HashMap<String, GenericIndex>,
        bindings: &mut Bindings,
        span: Span,
    ) {
        let mut order = names.keys().cloned().collect::<Vec<_>>();
        order.sort_unstable();
        // A symbolic parameter has no concrete methods to inspect. Its
        // declared bound can still supply arguments of the same capability:
        // Reader<U> forwarded to Reader<R> proves R = U.
        let mut seen = HashSet::new();
        loop {
            let count = bindings.len();
            for name in &order {
                let id = names[name];
                let Some(&actual) = bindings.get(&id) else {
                    continue;
                };
                let Some(source) = self.generic(actual) else {
                    continue;
                };
                if !seen.insert(id) {
                    continue;
                }
                let Some(required) = self.s.get_generic(id).bound.as_ref() else {
                    continue;
                };
                let Some(provided) = self
                    .owner_bounds
                    .get(&source)
                    .filter(|b| b.id == required.id)
                    .or(self.s.get_generic(source).bound.as_ref())
                    .filter(|b| b.id == required.id && b.args.len() == required.args.len())
                else {
                    continue;
                };
                let pairs = required
                    .args
                    .iter()
                    .copied()
                    .zip(provided.args.iter().copied())
                    .collect::<Vec<_>>();
                for (pattern, given) in pairs {
                    if pattern.is_empty()
                        || given.is_empty()
                        || self.is_spread(pattern)
                        || self.is_spread(given)
                    {
                        continue;
                    }
                    for (key, value) in crate::infer::result_bindings(pattern, given, names, self.s)
                    {
                        bindings.entry(key).or_insert(value);
                    }
                }
            }
            if bindings.len() == count || bindings.len() == names.len() {
                break;
            }
        }
        // For actual implementations use the same guaranteed-method inference
        // as concrete calls. Never demand completion for symbolic projections.
        if bindings.len() < names.len() {
            let _ = crate::infer::infer_requirements(self.c, &order, names, bindings, span, self.s);
        }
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
        let given = self.callable_result(given, span).unwrap_or(given);
        if given.is_empty() {
            return;
        }
        let Some(required) = &self.s.get_generic(id).bound else {
            return;
        };
        // An unresolved trailing pack is interned as a single symbolic slot.
        // Compare the originating pack's guarantees with the required summary.
        let given = match self.s.get_type(given) {
            CompileType::TypePack(items)
                if self.s.get_generic(id).type_pack
                    && items.len() == 1
                    && pack::parameter(items[0], self.s).is_some() =>
            {
                items[0]
            }
            _ => given,
        };
        let Some(source) = self.generic(given) else {
            // An entirely concrete argument in an otherwise generic body must
            // satisfy the same contract now. Never instantiate a missing slot.
            if given.is_generic(self.s)
                || required
                    .args
                    .iter()
                    .any(|t| !t.is_empty() && t.is_generic(self.s))
            {
                return self.defer(DeferredReason::Specialization, span);
            }
            if let Err(reason) = constraints::check(self.c, self.s, id, given, bindings, span) {
                self.error(span, reason);
            }
            return;
        };
        let parameter = self.s.get_generic(source);
        if parameter.type_pack && !self.s.get_generic(id).type_pack {
            return self.defer(DeferredReason::PackWidth, span);
        }
        if parameter
            .projection
            .as_ref()
            .is_some_and(|p| p.associated_owner().is_some())
            && self.projected_summary(given).is_none()
        {
            return self.defer(DeferredReason::Projection, span);
        }
        let decl = constraints::declaration(required.id, self.s);
        let Some(wanted) = decl.summary.as_ref() else {
            return;
        };
        let guaranteed = self
            .summary(given)
            .is_some_and(|have| have.contains(wanted));
        let arguments = self
            .owner_bounds
            .get(&source)
            .filter(|b| b.id == required.id)
            .or(parameter.bound.as_ref())
            .filter(|b| b.id == required.id)
            .map_or(ProofResult::Proven, |bound| {
                mlc_gsir::verify::sequence_proof(
                    &required.args,
                    &bound.args,
                    |ty| self.is_spread(ty),
                    |pattern, actual| {
                        let Some(expected) = self.bound_type(pattern, bindings) else {
                            return ProofResult::Deferred(DeferredReason::Specialization);
                        };
                        ProofResult::known(if expected.is_empty() || actual.is_empty() {
                            expected == actual
                        } else {
                            expected.same_argument(actual, self.s)
                        })
                    },
                )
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
            let proof = self.call_signature_matches(given, &method, args, span);
            if (self.rejected(proof, span) || !(guaranteed || standalone)) && !self.c.is_poisoned()
            {
                self.error(span, format!("Generic argument must satisfy `{name}`"));
            }
            return;
        }
        let name = decl.syntax.name.clone();
        if !guaranteed || self.rejected(arguments, span) {
            self.error(span, format!("Generic argument must satisfy `{name}`"));
        }
    }
}

#[cfg(test)]
mod tests;
