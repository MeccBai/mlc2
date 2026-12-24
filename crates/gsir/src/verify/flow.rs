use super::*;
impl<H: Host> Verifier<'_, H> {
    // Each value expression owns one result slot. Nested expressions must
    // restore their parent's target before the enclosing yield is checked.
    pub(super) fn control_value(
        &mut self,
        i: &crate::Instruction,
        span: Span,
        expected: Ty<H>,
    ) -> Ty<H> {
        let outer = std::mem::replace(&mut self.result, expected);
        let value = i.interpret(self, span).flatten();
        self.result = outer;
        value
    }
    fn record(&mut self, place: Place, ty: Ty<H>, consume: bool, span: Span) {
        // Concrete move/borrow rules remain the securer's responsibility.
        let consume = consume && ty.is_some_and(|t| self.host.consumes_value(t));
        self.flow.graph.emit(Event::Read {
            place,
            consume,
            span,
        });
    }

    pub(super) fn access(&mut self, name: &str, consume: bool, span: Span) -> Ty<H> {
        let ty = self.flow.local(name).copied().flatten();
        if let Some(slot) = self.flow.binding(name) {
            self.record(Place::root(slot), ty, consume, span);
        }
        ty
    }

    pub(super) fn field_access(&mut self, expr: &Operand, ty: Ty<H>, consume: bool) {
        if let Expr::Member { base, .. } = &expr.0
            && let Some(place) = self.flow.place(&expr.0, self.slot_names)
        {
            self.flow.graph.project(base.1, &place);
            self.record(place, ty, consume, expr.1);
        }
    }

    pub(super) fn finish_flow(&mut self) {
        for (place, span) in self.flow.graph.conflicts() {
            let mut name = self.flow.name(place.slot).to_owned();
            for field in place.fields {
                name.push('.');
                name.push_str(&field);
            }
            self.error(
                span,
                format!("Repeated use of moved `{name}` requires a Copy constraint"),
            );
        }
    }

    pub(super) fn variable(&mut self, var: &Variable) {
        let declared = var.ty.as_ref().and_then(|raw| {
            // Inferred resource policies and const lengths need concrete initializer data.
            if matches!(
                raw.0,
                TempType::InferredResource | TempType::MetaArray { .. }
            ) {
                return None;
            }
            let t = if matches!(
                raw.0,
                TempType::Path(_)
                    | TempType::Reference { .. }
                    | TempType::Resource { .. }
                    | TempType::Projection(..)
                    | TempType::Array { .. }
                    | TempType::Function { .. }
            ) {
                self.host.variable_type(raw)?
            } else {
                self.host.resolve(&raw.0)?
            };
            self.host.check_projection(t, raw.1, &mut HashSet::new());
            Some(t)
        });
        let actual = self.operand_as(&var.initializer, true, declared);
        self.host
            .compatible_operand(declared, actual, &var.initializer);
        self.local(&var.name, declared.or(actual), var.name_span);
    }

    pub(super) fn local(&mut self, name: &str, ty: Ty<H>, span: Span) {
        if self.flow.local(name).is_some() || self.host.type_parameter(name).is_some() {
            self.host.duplicate_variable(name, span);
            return;
        }
        self.flow.declare(name, ty);
    }
}

impl<H: Host> Target for Verifier<'_, H> {
    type Condition = (usize, Span);
    type Statement = Ty<H>;

    fn emit(&mut self, op: &Operation, span: Span) -> Option<Self::Statement> {
        Some(self.operation(op, span))
    }
    fn condition(&mut self, value: &Operand) -> Option<Self::Condition> {
        let start = self.flow.graph.emit(Event::Join);
        let ty = self.operand(value, false);
        self.host.boolean(ty, value.1);
        Some((start, value.1))
    }
    fn enter(&mut self, region: Region) {
        self.flow.begin(region);
    }
    fn leave(&mut self) {
        self.flow.leave()
    }
    fn branch(
        &mut self,
        (_, span): Self::Condition,
        yes: Vec<Ty<H>>,
        otherwise: Option<Vec<Ty<H>>>,
    ) -> Ty<H> {
        self.flow.branch(otherwise.is_some());
        let left = yes.last().copied().flatten();
        let right = otherwise?.last().copied().flatten();
        self.host.compatible(left, right, span);
        left.or(right)
    }
    fn while_loop(&mut self, (start, _): Self::Condition, _: Vec<Ty<H>>) -> Ty<H> {
        self.flow.while_loop(start);
        None
    }
    fn anonymous(&mut self, body: Vec<Ty<H>>) -> Ty<H> {
        self.flow.anonymous();
        body.last().copied().flatten()
    }
}
