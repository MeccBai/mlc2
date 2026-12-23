//! Operations which still carry syntax share the same lexical scope and
//! control-flow graph as instructions emitted directly by the GSIR binder.
use super::*;

impl<H: Host> Verifier<'_, H> {
    fn block(&mut self, scope: &TempScope) -> Ty<H> {
        let mut result = None;
        for (stmt, span) in &scope.statements {
            let value = self.lower(stmt, *span);
            if matches!(stmt, TempStmt::Tail(_) | TempStmt::Yield(_)) {
                result = value;
            }
        }
        result
    }

    fn arm(
        &mut self,
        scope: &TempScope,
        binding: Option<(&Spanned<String>, Ty<H>)>,
    ) -> (Option<usize>, Ty<H>) {
        self.flow.begin(Region::Branch);
        if let Some((name, ty)) = binding {
            self.local(&name.0, ty, name.1);
        }
        let result = self.block(scope);
        (self.flow.end(), result)
    }

    fn merge_arms(&mut self, arms: Vec<(Option<usize>, Ty<H>)>, span: Span) -> Ty<H> {
        self.flow.graph.join(arms.iter().map(|a| a.0));
        let mut result = None;
        for (_, ty) in arms {
            if result.is_none() {
                result = ty;
            } else {
                self.host.compatible(result, ty, span);
            }
        }
        result
    }

    fn iterator_item(&mut self, iter: Ty<H>, mode: TempForBinding, span: Span) -> Ty<H> {
        let ty = iter.filter(|t| !self.host.empty(*t))?;
        let owner = match self.host.shape(ty) {
            Shape::Reference { base, .. } => base,
            _ => ty,
        };
        if !matches!(self.host.shape(owner), Shape::Generic { .. }) {
            return None;
        }
        let accessor = match mode {
            TempForBinding::Value => "get_value",
            TempForBinding::Ref => "get_ref",
            TempForBinding::MutRef => "get_mut",
        };
        for (name, mutable) in [
            ("has_next", false),
            ("to_next", true),
            (accessor, mode != TempForBinding::Ref),
        ] {
            let Some(method) = self
                .host
                .summary(owner)
                .and_then(|s| s.invocation(name, None))
            else {
                // Report the missing requirement with the normal method diagnostic.
                return self.host.method(owner, name, &[], span);
            };
            let sig = &method.signature;
            if !sig.receiver.present()
                || sig.receiver.owned()
                || sig.receiver.mutable() != mutable
                || !sig.params.is_empty()
                || sig.return_type.is_some() == (name == "to_next")
            {
                self.error(span, format!("Invalid iterator signature for `{name}`"));
                return None;
            }
        }
        let test = self.host.method(owner, "has_next", &[], span);
        self.host.boolean(test, span);
        let item = self.host.method(owner, accessor, &[], span)?;
        if mode != TempForBinding::Value
            && !matches!(self.host.shape(item),Shape::Reference{owned:false,mutable,..} if mutable==(mode==TempForBinding::MutRef))
        {
            self.error(
                span,
                format!("Invalid iterator reference returned by `{accessor}`"),
            );
            return None;
        }
        Some(item)
    }
    pub(super) fn lower(&mut self, stmt: &TempStmt, span: Span) -> Ty<H> {
        use TempStmt::*;
        match stmt {
            Variable(var) => self.variable(var),
            Expression(expr) => {
                self.expr(expr, false);
            }
            Tail(value) | Yield(value) => return self.expr(value, true),
            Return(value) => {
                if let Some(expr) = value {
                    let ty = self.expr(expr, true);
                    self.host.compatible(self.returns, ty, expr.1);
                }
                self.flow.graph.tail = None;
            }
            Assignment { target, value } => {
                let expected = self.expr(target, false);
                let place = self.flow.place(&target.0);
                if let Some(p) = &place {
                    self.flow.graph.project(target.1, p);
                }
                let actual = self.expr(value, true);
                self.host.compatible(expected, actual, value.1);
                if let Some(p) = place {
                    self.flow.graph.emit(Event::Initialize(p));
                }
            }
            CompoundAssignment { target, op, value } => {
                self.expr(
                    &(
                        TempExpr::Binary {
                            operands: vec![target.clone(), value.clone()],
                            operators: vec![op.clone()],
                        },
                        span,
                    ),
                    false,
                );
            }
            If {
                condition,
                then_scope,
                else_scope,
            } => {
                let ty = self.expr(condition, false);
                self.host.boolean(ty, condition.1);
                let yes = self.arm(then_scope, None);
                let no = match else_scope {
                    Some(scope) => self.arm(scope, None),
                    None => (self.flow.graph.tail, None),
                };
                return self.merge_arms(vec![yes, no], span);
            }
            While { condition, scope } => {
                let start = self.flow.graph.emit(Event::Join);
                let ty = self.expr(condition, false);
                self.host.boolean(ty, condition.1);
                self.flow.begin(Region::Loop);
                self.block(scope);
                let exit = self.flow.end();
                self.flow.end_loop(start, exit);
            }
            For {
                binding,
                mode,
                iterator,
                scope,
            } => {
                let ty = self.expr(iterator, true);
                let item = self.iterator_item(ty, *mode, iterator.1);
                let start = self.flow.graph.emit(Event::Join);
                self.flow.begin(Region::Loop);
                self.local(&binding.0, item, binding.1);
                self.block(scope);
                let exit = self.flow.end();
                self.flow.end_loop(start, exit);
            }
            Match { value, branches } => {
                let ty = self.expr(value, false);
                let mut arms = Vec::new();
                let mut default = false;
                let mut labels = Vec::new();
                for (pattern, scope) in branches {
                    match pattern {
                        TempMatchPattern::Default => {
                            if default {
                                self.error(span, "Duplicate default branch");
                            }
                            default = true;
                        }
                        TempMatchPattern::Expression(expr) => {
                            let pattern = self.expr(expr, false);
                            self.host.compatible(ty, pattern, expr.1);
                            if let TempExpr::Path(p) = &expr.0
                                && let Some(label) = self.host.enum_label(p)
                            {
                                labels.push(label);
                            }
                        }
                    }
                    arms.push(self.arm(scope, None));
                }
                if !default
                    && let Some(t) = ty.filter(|t| !self.host.empty(*t))
                    && labels.len() == branches.len()
                    && self.host.missing_enum_label(t, &labels)
                {
                    self.error(span, "Enum match must be exhaustive");
                }
                return self.merge_arms(arms, span);
            }
            VariantMatch {
                binding,
                value,
                branches,
            } => {
                let ty = self.expr(value, true);
                let mut reference = None;
                let count = ty.filter(|t| !self.host.empty(*t)).and_then(|ty| {
                    let owner = match self.host.shape(ty) {
                        Shape::Reference { base, mutable, .. } => {
                            reference = Some(mutable);
                            base
                        }
                        _ => ty,
                    };
                    self.host.variant_count(owner)
                });
                let mut arms = Vec::new();
                let mut default = false;
                let mut seen = HashSet::new();
                for (candidate, scope) in branches {
                    let local = if let Some((pattern, at)) = candidate {
                        let mut ty = self.host.resolve(pattern);
                        if let Some(t) = ty {
                            if !seen.insert(t) {
                                self.error(*at, "Duplicate union match branch");
                            }
                            if let Some(mutable) = reference {
                                ty = Some(self.host.make_ref(t, mutable));
                            }
                        }
                        Some((binding, ty))
                    } else {
                        if default {
                            self.error(span, "Duplicate default branch");
                        }
                        default = true;
                        None
                    };
                    arms.push(self.arm(scope, local));
                }
                if !default && count.is_some_and(|n| n > branches.len()) {
                    self.error(span, "Union match must be exhaustive");
                }
                return self.merge_arms(arms, span);
            }
            Environment { bindings, scope } => {
                for entry in bindings {
                    self.expr(&entry.value, true);
                }
                let (exit, result) = self.arm(scope, None);
                self.flow.graph.tail = exit;
                return result;
            }
            Anonymous(scope) => {
                let (exit, result) = self.arm(scope, None);
                self.flow.graph.tail = exit;
                return result;
            }
            Break | Continue => {
                if !self.flow.loop_exit(matches!(stmt, Break)) {
                    self.error(span, "Loop control outside loop");
                }
            }
            // Compile-time branches must only visit the selected expansion.
            StaticIf { .. }
            | StaticMatch { .. }
            | MacroSelect { .. }
            | MacroContain { .. }
            | MacroPanic(_)
            | Precheck { .. }
            | MacroAssert(_)
            | MacroFor { .. } => {}
        }
        None
    }
}
