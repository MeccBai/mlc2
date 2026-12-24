//! Carry aggregate expectations into children without revisiting their moves.
//! Field layouts and type interning stay with the resolver in the defining module.
use super::positions::Positions;
use super::*;

fn positions(values: &[Operand]) -> Positions {
    Positions::new(
        values.len(),
        values
            .iter()
            .enumerate()
            .filter_map(|(i, v)| matches!(v.0, Expr::Spread { .. }).then_some(i)),
    )
}

pub trait Aggregates: TypeSystem {
    type Unit: Copy;
    fn list_type(&mut self, element: Self::Type, length: usize) -> Self::Type;
    fn check_list(&mut self, owner: Self::Type, supplied: usize, exact: bool, span: Span);
    fn initializer_owner(
        &mut self,
        target: Option<&Spanned<TempType>>,
        expected: Ty<Self>,
        count: usize,
    ) -> (Ty<Self>, Option<Self::Unit>);
    fn infer_initializer(
        &mut self,
        template: Self::Unit,
        actual: &[(Span, Self::Type)],
        span: Span,
    ) -> Ty<Self>;
    fn field_targets(&mut self, owner: Self::Type, span: Span) -> Option<Vec<Self::Type>>;
    fn union_child(&mut self, owner: Self::Type, path: &[String], span: Span) -> Ty<Self>;
    fn check_union(&mut self, owner: Self::Type, actual: Vec<Ty<Self>>, span: Span);
}

impl<H: Host> Verifier<'_, H> {
    pub(super) fn constructor_target(&mut self, e: &Operand, expected: Ty<H>) -> Ty<H> {
        let owner = expected.filter(|t| !self.host.empty(*t))?;
        self.candidate_target(e, owner).or(Some(owner))
    }

    fn candidate_target(&mut self, e: &Operand, owner: H::Type) -> Ty<H> {
        let path = match &e.0 {
            Expr::Group(inner) => return self.candidate_target(inner, owner),
            Expr::Init {
                target: Some((TempType::Path(p), _)),
                ..
            } => p.segments.as_slice(),
            Expr::Call {
                callee: Callee::Named((p, _)),
                ..
            } if p.segments.len() > 1 => p.segments.split_last()?.1,
            _ => return None,
        };
        self.host.union_child(owner, path, e.1)
    }

    pub(super) fn array(&mut self, values: &[Operand], expected: Ty<H>, span: Span) -> Ty<H> {
        let declared = expected.and_then(|t| match self.host.shape(t) {
            Shape::List(element) => Some((t, element)),
            _ => None,
        });
        let supplied = positions(values);
        if !supplied.fixed() {
            self.host.defer(DeferredReason::PackWidth, span);
        }
        if let Some((owner, element)) = declared {
            self.host
                .check_list(owner, supplied.minimum(), supplied.fixed(), span);
            for v in values {
                let actual = self.operand_as(v, true, Some(element));
                if !matches!(v.0, Expr::Spread { .. }) {
                    self.host.compatible_operand(Some(element), actual, v);
                }
            }
            return Some(owner);
        }
        // As for an ordinary array literal, only the first element determines
        // its type. Do not supply it as context to later generic calls.
        let actual = self.args(values);
        let element = actual
            .first()
            .copied()
            .flatten()
            .filter(|t| !self.host.empty(*t))?;
        for (&ty, v) in actual.iter().zip(values).skip(1) {
            if !matches!(v.0, Expr::Spread { .. }) {
                self.host.compatible_operand(Some(element), ty, v);
            }
        }
        supplied
            .fixed()
            .then(|| self.host.list_type(element, values.len()))
    }

    pub(super) fn initializer(
        &mut self,
        target: Option<&Spanned<TempType>>,
        values: &[Operand],
        expected: Ty<H>,
        span: Span,
    ) -> Ty<H> {
        let (known, infer) = self.host.initializer_owner(target, expected, values.len());
        if let (Some((_, location)), Some(ty)) = (target, known) {
            self.host
                .check_projection(ty, *location, &mut HashSet::new());
        }
        let supplied = positions(values);
        let mut fields = known.and_then(|owner| self.host.field_targets(owner, span));
        let expected = fields.as_ref().map(|fields| {
            Positions::new(
                fields.len(),
                fields.iter().enumerate().filter_map(|(i, &ty)| {
                    matches!(
                        self.host.shape(ty),
                        Shape::Generic { pack: true, .. } | Shape::Pack(_)
                    )
                    .then_some(i)
                }),
            )
        });
        if !supplied.fixed() || expected.as_ref().is_some_and(|p| !p.fixed()) {
            self.host.defer(DeferredReason::PackWidth, span);
        }
        // Only a unique named candidate supplies context to a union payload.
        // The union itself would incorrectly become the child's result hint.
        let union = match (target, known, values) {
            (Some(_), Some(owner), [child]) if self.host.variant_count(owner).is_some() => {
                self.candidate_target(child, owner)
            }
            _ => None,
        };
        let actual: Vec<_> = values
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let hint = expected
                    .as_ref()
                    .and_then(|p| supplied.index(i, p))
                    .and_then(|j| fields.as_ref()?.get(j).copied())
                    .or(union);
                self.operand_as(v, true, hint)
            })
            .collect();
        let owner = if let Some(unit) = infer {
            if !supplied.fixed() {
                return None;
            }
            let children = values
                .iter()
                .zip(&actual)
                .map(|(v, &t)| Some((v.1, t.filter(|t| !self.host.empty(*t))?)))
                .collect::<Option<Vec<_>>>()?;
            let owner = self.host.infer_initializer(unit, &children, span)?;
            fields = self.host.field_targets(owner, span);
            owner
        } else {
            known?
        };
        if let Some(fields) = fields {
            let expected = expected.unwrap_or_else(|| Positions::exact(fields.len()));
            if supplied.fixed() && supplied.minimum() < expected.minimum()
                || expected.fixed() && supplied.minimum() > expected.minimum()
            {
                self.error(
                    span,
                    format!(
                        "Expected {}{} initializer values, found {}{}",
                        if expected.fixed() { "" } else { "at least " },
                        expected.minimum(),
                        if supplied.fixed() { "" } else { "at least " },
                        supplied.minimum()
                    ),
                );
            }
            for (i, (v, ty)) in values.iter().zip(actual).enumerate() {
                if let Some(j) = supplied.index(i, &expected) {
                    self.host.compatible_operand(Some(fields[j]), ty, v);
                }
            }
        } else if self.host.variant_count(owner).is_some() {
            // If a fixed payload is present, all spreads must contribute zero.
            if supplied.fixed() || supplied.minimum() > 0 {
                let fixed = actual
                    .into_iter()
                    .zip(values)
                    .filter_map(|(ty, v)| (!matches!(v.0, Expr::Spread { .. })).then_some(ty))
                    .collect();
                self.host.check_union(owner, fixed, span);
            }
        }
        Some(owner)
    }
}
