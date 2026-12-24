use super::*;
impl<H: Host> Verifier<'_, H> {
    fn spread(&mut self, binding: &str, sequence: &Operand, body: &Block) -> H::Type {
        if let Some(raw) = sequence.0.spread_source() {
            if let Some(ty) = self.host.variable_type(raw) {
                self.host.check_projection(ty, raw.1, &mut HashSet::new());
            }
        } else {
            self.error(
                sequence.1,
                "Expected std::meta::members_of<T>() in an expression list",
            );
        }
        if let Some(value) = body.spread_value() {
            let mut nested = Verifier {
                host: &mut *self.host,
                slot_names: self.slot_names,
                flow: self.flow.expansion(binding),
                returns: self.returns,
                result: None,
            };
            nested.operand(value, false);
        } else {
            self.error(sequence.1, "Expected one expression in static for");
        }
        self.host.spread_marker()
    }

    fn base(&mut self, base: &Operand, indirect: bool) -> Ty<H> {
        let t = self.operand(base, false)?;
        if self.host.empty(t) {
            return None;
        }
        if !indirect {
            Some(t)
        } else if self.host.is_ref(t) {
            self.host.deref(t)
        } else {
            self.host.operator(t, &Operator::Dereference, &[], base.1)
        }
    }
    pub(super) fn args(&mut self, args: &[Operand]) -> Vec<Ty<H>> {
        args.iter().map(|a| self.operand(a, true)).collect()
    }
    fn invocation(
        &mut self,
        callee: &Callee,
        args: &[Operand],
        expected: Ty<H>,
        span: Span,
    ) -> Ty<H> {
        // Const parameters enter the proof environment separately from lexical slots.
        let local = match callee {
            Callee::Named((p, at))
                if p.segments.len() == 1 && self.flow.local(&p.segments[0]).is_some() =>
            {
                Some((p.segments[0].as_str(), *at))
            }
            Callee::Expr(e) => match e.as_ref() {
                (Expr::Read(slot), at) => Some((self.slot_names[*slot].as_str(), *at)),
                _ => None,
            },
            _ => None,
        };
        let (owner, receiver, at) = if let Some((name, at)) = local {
            let owner = self.access(name, false, at);
            if let Some(t) = owner
                && self.host.consuming(t, "")
            {
                self.access(name, true, at);
            }
            (owner, false, span)
        } else if let Callee::Expr(e) = callee {
            if let Expr::Member {
                base,
                name,
                indirect,
                name_span,
                ..
            } = &e.0
            {
                let owner = self.base(base, *indirect);
                if let Some(t) = owner
                    && self.host.consuming(t, name)
                    && !indirect
                {
                    self.consume_place(base, t);
                }
                (owner, self.is_receiver(base), *name_span)
            } else {
                (self.operand(e, false), false, span)
            }
        } else {
            if let Callee::Named((path, _))
            | Callee::GenericPath { path, .. }
            | Callee::PartialPath { path, .. } = callee
                && path.segments == ["function_get"]
            {
                if let [(Expr::Path(target), at)] = args {
                    return self.host.function_address(target, *at);
                }
                return None;
            }
            (None, false, span)
        };
        // Prepare once. Calls nested in arguments each own a separate plan.
        // Even an invalid callee must not suppress independent argument errors.
        let plan = if local.is_some() && owner.is_none() {
            None
        } else {
            self.host
                .plan_call(callee, owner, receiver, args.len(), expected, at)
        };
        let targets = plan
            .as_ref()
            .map(|p| self.host.argument_targets(p, at))
            .unwrap_or_default();
        let mut actual = Vec::with_capacity(args.len());
        let mut aligned = true;
        for (i, arg) in args.iter().enumerate() {
            let hint = if aligned {
                targets.get(i).copied().flatten()
            } else {
                None
            };
            let ty = self.operand_as(arg, true, hint);
            if ty.is_some_and(|t| {
                self.host.empty(t)
                    || matches!(
                        self.host.shape(t),
                        Shape::Generic { pack: true, .. } | Shape::Pack(_)
                    )
            }) {
                aligned = false;
            }
            actual.push(ty);
        }
        self.host.finish_call(plan?, args, &actual, at)
    }
    fn consume_place(&mut self, e: &Operand, t: H::Type) {
        match &e.0 {
            Expr::Read(slot) => {
                self.access(&self.slot_names[*slot], true, e.1);
            }
            Expr::Path(p) if p.segments.len() == 1 && self.flow.local(&p.segments[0]).is_some() => {
                self.access(&p.segments[0], true, e.1);
            }
            Expr::Member { .. } => self.field_access(e, Some(t), true),
            Expr::Group(v) => self.consume_place(v, t),
            _ => {}
        }
    }
    pub(super) fn operand(&mut self, e: &Operand, consume: bool) -> Ty<H> {
        self.operand_as(e, consume, None)
    }
    pub(super) fn operand_as(&mut self, e: &Operand, consume: bool, expected: Ty<H>) -> Ty<H> {
        let span = e.1;
        let expected = self.constructor_target(e, expected);
        match &e.0 {
            Expr::Read(slot) => self.access(&self.slot_names[*slot], consume, span),
            Expr::Path(p) if p.segments.len() == 1 && self.flow.local(&p.segments[0]).is_some() => {
                self.access(&p.segments[0], consume, span)
            }
            Expr::Path(p) => self.host.path(p, span),
            Expr::Literal { kind, text } => self.host.literal(kind, text, expected),
            Expr::Group(v) => self.operand_as(v, consume, expected),
            Expr::Control(stmt) => self.control_value(stmt, span, expected),
            Expr::Call { callee, args } => self.invocation(callee, args, expected, span),
            Expr::Member {
                base,
                name,
                name_span,
                indirect,
                ..
            } => {
                let owner = self.base(base, *indirect)?;
                let receiver = self.is_receiver(base);
                let t = self.host.field_on(owner, name, receiver, *name_span);
                if !indirect {
                    self.field_access(e, t, consume);
                }
                t
            }
            Expr::Unary { op, value } => {
                let t = self.operand(value, matches!(op, Operator::ConditionalReturn))?;
                if self.host.empty(t) {
                    return None;
                }
                match op {
                    Operator::AddressOf | Operator::MutOf => {
                        Some(self.host.make_ref(t, *op == Operator::MutOf))
                    }
                    Operator::Dereference if self.host.is_ref(t) => self.host.deref(t),
                    Operator::ConditionalReturn => {
                        self.host.propagation_success(t, self.returns, span)
                    }
                    _ => self.host.operator(t, op, &[], span),
                }
            }
            Expr::Binary {
                operands,
                operators,
            } => {
                // Index expressions evaluate the subscript before the base.
                if let ([left, right], [op]) = (operands.as_slice(), operators.as_slice()) {
                    let (lhs, rhs) = if *op == Operator::Index {
                        let index = self.operand(right, false);
                        (self.operand(left, false), index)
                    } else {
                        (self.operand(left, false), self.operand(right, false))
                    };
                    return self.host.operator(lhs?, op, &[rhs], span);
                }
                let values = operands
                    .iter()
                    .map(|v| (self.operand(v, false), v.1))
                    .collect();
                self.host.infix(values, operators)
            }
            Expr::Init { target, values } => {
                self.initializer(target.as_ref(), values, expected, span)
            }
            Expr::Array(values) => self.array(values, expected, span),
            Expr::Spread {
                binding,
                sequence,
                body,
                ..
            } => Some(self.spread(&binding.0, sequence, body)),
            // Only the member name is supplied by expansion. Its base can
            // still contain a bad fixed path or a nested call.
            Expr::MacroMember { base, .. } => {
                self.operand(base, false);
                None
            }
            // Macro inputs are syntax. Expansion determines their evaluation order and multiplicity.
            Expr::MacroCall { .. }
            | Expr::MacroAutoCall { .. }
            | Expr::MacroLiteral { .. }
            | Expr::MacroRequire { .. }
            | Expr::MacroContain { .. } => None,
        }
    }
}
