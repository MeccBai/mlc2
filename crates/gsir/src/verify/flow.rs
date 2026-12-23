use super::*;
impl<H: Host> Verifier<'_, H> {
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

    pub(super) fn field_access(&mut self, expr: &Spanned<TempExpr>, ty: Ty<H>, consume: bool) {
        if let TempExpr::Member { base, .. } = &expr.0
            && let Some(place) = self.flow.place(&expr.0)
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

    fn operand(&mut self, value: &Operand, consume: bool) -> Ty<H> {
        match value {
            Operand::Read { slot, span } => {
                let name = self
                    .params
                    .get(*slot)
                    .or_else(|| self.flow.slot(*slot))?
                    .clone();
                self.access(&name, consume, *span)
            }
            Operand::Resolve(expr) => self.expr(expr, consume),
        }
    }
    pub(super) fn variable(&mut self, var: &TempVar) {
        let actual = self.expr(&var.initializer, true);
        let declared = var.ty.as_ref().and_then(|raw| {
            // Inferred resource policies and const lengths need concrete initializer data.
            if matches!(
                raw.0,
                TempType::InferredResource | TempType::MetaArray { .. }
            ) {
                return actual;
            }
            let t = if matches!(
                raw.0,
                TempType::Path(_)
                    | TempType::Reference { .. }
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
        self.host.compatible(declared, actual, var.initializer.1);
        self.local(
            &var.name,
            if var.ty.is_some() { declared } else { actual },
            var.name_span,
        );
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
    type Condition = usize;
    type Statement = ();

    fn emit(&mut self, op: &Operation, span: Span) -> Option<()> {
        match op {
            Operation::Declare { slot, variable } => {
                self.variable(variable);
                self.flow.bind_slot(*slot, variable.name.clone());
            }
            Operation::Return(value) => {
                if let Some(value) = value {
                    let actual = self.operand(value, true);
                    self.host.compatible(self.returns, actual, value.span());
                }
                self.flow.graph.tail = None;
            }
            Operation::Evaluate(value) => {
                self.operand(value, false);
            }
            Operation::Lower(stmt) => {
                self.lower(stmt, span);
            }
        }
        Some(())
    }
    fn condition(&mut self, value: &Operand) -> Option<usize> {
        let start = self.flow.graph.emit(Event::Join);
        let ty = self.operand(value, false);
        self.host.boolean(ty, value.span());
        Some(start)
    }
    fn enter(&mut self, region: Region) {
        self.flow.begin(region);
    }
    fn leave(&mut self) {
        self.flow.leave()
    }
    fn branch(&mut self, _: usize, _: Vec<()>, otherwise: Option<Vec<()>>) {
        self.flow.branch(otherwise.is_some())
    }
    fn while_loop(&mut self, start: usize, _: Vec<()>) {
        self.flow.while_loop(start)
    }
    fn anonymous(&mut self, _: Vec<()>) {
        self.flow.anonymous()
    }
}
