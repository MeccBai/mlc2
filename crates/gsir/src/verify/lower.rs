//! Structured statements and expression-local syntax share flow and pattern checks.
use super::*;

impl<H: Host> Verifier<'_, H> {
    fn arm(
        &mut self,
        scope: &Block,
        binding: Option<(&Spanned<String>, Ty<H>)>,
    ) -> (Option<usize>, Ty<H>) {
        self.flow.begin(Region::Branch);
        if let Some((name, ty)) = binding {
            self.local(&name.0, ty, name.1);
        }
        let result = scope
            .interpret(self)
            .and_then(|body| body.last().copied().flatten());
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

    fn assignment(&mut self, target: &Operand, op: Option<&Operator>, span: Span, value: &Operand) {
        let expected = self.operand(target, false);
        if let Some(op) = op {
            let actual = self.operand(value, false);
            if let Some(owner) = expected {
                self.host.operator(owner, op, &[actual], span);
            }
            return;
        }
        let place = self.flow.place(&target.0, self.slot_names);
        if let Some(p) = &place {
            self.flow.graph.project(target.1, p);
        }
        let actual = self.operand_as(value, true, expected);
        self.host.compatible_operand(expected, actual, value);
        if let Some(p) = place {
            self.flow.graph.emit(Event::Initialize(p));
        }
    }

    fn for_loop(
        &mut self,
        binding: &Spanned<String>,
        mode: TempForBinding,
        ty: Ty<H>,
        at: Span,
        scope: &Block,
    ) {
        let item = self.iterator_item(ty, mode, at);
        let start = self.flow.graph.emit(Event::Join);
        self.flow.begin(Region::Loop);
        self.local(&binding.0, item, binding.1);
        let _ = scope.interpret(self);
        let exit = self.flow.end();
        self.flow.end_loop(start, exit);
    }

    fn match_value(&mut self, ty: Ty<H>, branches: &[(Pattern, Block)], span: Span) -> Ty<H> {
        let mut arms = Vec::new();
        let mut default = false;
        let mut labels = Vec::new();
        for (pattern, scope) in branches {
            match pattern {
                Pattern::Default => {
                    if default {
                        self.error(span, "Duplicate default branch");
                    }
                    default = true;
                }
                Pattern::Expression(expr) => {
                    let pattern = self.operand(expr, false);
                    self.host.compatible(ty, pattern, expr.1);
                    if let Expr::Path(p) = &expr.0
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
        self.merge_arms(arms, span)
    }

    fn match_variant(
        &mut self,
        binding: &Spanned<String>,
        ty: Ty<H>,
        branches: &[(Option<Spanned<TempType>>, Block)],
        span: Span,
    ) -> Ty<H> {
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
        self.merge_arms(arms, span)
    }

    fn environment(&mut self, bindings: &[EnvBinding], scope: &Block) -> Ty<H> {
        for entry in bindings {
            self.operand(&entry.value, true);
        }
        let (exit, result) = self.arm(scope, None);
        self.flow.graph.tail = exit;
        result
    }

    fn loop_control(&mut self, is_break: bool, span: Span) {
        if !self.flow.loop_exit(is_break) {
            self.error(span, "Loop control outside loop");
        }
    }

    pub(super) fn operation(&mut self, op: &Operation, span: Span) -> Ty<H> {
        match op {
            Operation::Declare { variable, slot } => {
                if matches!(
                    variable.value_type,
                    mlc_syntax::language::ValueType::Constant
                ) {
                    self.host.constant_slot(*slot);
                }
                self.variable(variable);
            }
            Operation::Return(value) => {
                if let Some(value) = value {
                    let actual = self.operand_as(value, true, self.returns);
                    self.host.compatible_operand(self.returns, actual, value);
                } else if let Some(expected) = self.returns {
                    self.host.check_bare_return(expected, span);
                }
                self.flow.graph.tail = None;
            }
            Operation::Evaluate(value) => {
                self.operand(value, false);
            }
            Operation::Tail(value) => return self.operand(value, true),
            Operation::Yield(value) => {
                let actual = self.operand_as(value, true, self.result);
                self.host.compatible_operand(self.result, actual, value);
                if self.result.is_none() {
                    self.result = actual.filter(|&t| !self.host.empty(t));
                }
                return self.result;
            }
            Operation::Assign { target, op, value } => {
                self.assignment(target, op.as_ref(), span, value)
            }
            Operation::For {
                binding,
                mode,
                iterator,
                body,
                ..
            } => {
                let ty = self.operand(iterator, true);
                self.for_loop(binding, *mode, ty, iterator.1, body);
            }
            Operation::Match { value, branches } => {
                let ty = self.operand(value, false);
                return self.match_value(ty, branches, span);
            }
            Operation::VariantMatch {
                binding,
                value,
                branches,
                ..
            } => {
                let ty = self.operand(value, true);
                return self.match_variant(binding, ty, branches, span);
            }
            Operation::Environment { bindings, body } => {
                return self.environment(bindings, body);
            }
            Operation::Break | Operation::Continue => {
                self.loop_control(matches!(op, Operation::Break), span)
            }
        }
        None
    }
}
