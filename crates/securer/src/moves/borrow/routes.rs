//! Relative provenance for aggregates. Reuse Place for storage, and strip
//! function-local identities only at the summary boundary.
use super::expr::Value;
use super::*;
use mlc_core::ast::linear::SourceStep::{self, Field, Index};

impl Projection {
    fn step(&self) -> Option<SourceStep> {
        match self {
            Projection::Field(i) => Some(Field(*i)),
            Projection::Index(Element::Fixed(i)) => Some(Index((*i).try_into().ok())),
            Projection::Index(_) => Some(Index(None)),
            Projection::Indirect(_) => None,
        }
    }
}
fn projection(step: &SourceStep) -> Projection {
    match *step {
        Field(i) => Projection::Field(i),
        Index(i) => Projection::Index(i.map_or(Element::Unknown, |i| Element::Fixed(i as i128))),
    }
}

impl Value {
    pub(super) fn parts(&self) -> impl Iterator<Item = (&[SourceStep], &Origins)> {
        self.fields
            .iter()
            .map(|(k, v)| (k.as_slice(), v))
            .chain(self.fields.is_empty().then_some((&[][..], &self.ids)))
    }

    pub(super) fn add(&mut self, path: &[SourceStep], ids: &Origins) {
        if ids.is_empty() {
            return;
        }
        if !path.is_empty() || !self.fields.is_empty() {
            if self.fields.is_empty() && !self.ids.is_empty() {
                self.fields.insert(Vec::new(), self.ids.clone());
            }
            self.fields.entry(path.to_vec()).or_default().extend(ids);
        }
        self.ids.extend(ids);
    }

    pub(super) fn member(&mut self, step: SourceStep, value: &Value) {
        for (suffix, ids) in value.parts() {
            let mut path = vec![step];
            path.extend_from_slice(suffix);
            self.add(&path, ids);
        }
    }

    // Project the input, then preserve any unconsumed suffix in the result.
    pub(super) fn map_input(
        &mut self,
        value: &Value,
        source: &ReturnSource,
        trace: &mut Trace,
        symbols: &dyn TypeLookup,
    ) {
        for (path, ids) in value.parts() {
            if !path
                .iter()
                .zip(&source.input)
                .all(|(a, b)| projection(a).may_match(projection(b)))
            {
                continue;
            }
            let common = path.len().min(source.input.len());
            let mut output = source.output.clone();
            output.extend_from_slice(&path[common..]);
            self.add(
                &output,
                &trace.project_ids(ids, &source.input[common..], symbols),
            );
        }
    }
}

impl State {
    pub(super) fn store_value(&mut self, place: Place, value: &Value, strong: bool) {
        if value.fields.is_empty() {
            self.store(place, &value.ids, strong);
            return;
        }
        if strong {
            self.slots.retain(|(p, _)| !p.restored_by(&place));
        }
        for (suffix, ids) in &value.fields {
            let mut field = place.clone();
            field.projections.extend(suffix.iter().map(projection));
            self.store(field, ids, false);
        }
    }

    /// An empty local value (e.g. an externally supplied address) has no loans.
    /// Indirect storage without a matching slot has unknown contents.
    pub(super) fn read_into(
        &self,
        place: &Place,
        result: &mut Value,
        trace: &mut Trace,
        symbols: &dyn TypeLookup,
    ) -> bool {
        let mut known = !place.global
            && !place
                .projections
                .iter()
                .any(|p| matches!(p, Projection::Indirect(_)));
        for (stored, ids) in &self.slots {
            if !stored.overlaps(place) {
                continue;
            }
            known = true;
            let common = stored.projections.len().min(place.projections.len());
            let suffix: Vec<_> = stored.projections[common..]
                .iter()
                .map_while(Projection::step)
                .collect();
            if trace.summarizing && common < place.projections.len() {
                let input: Vec<_> = place.projections[common..]
                    .iter()
                    .map_while(Projection::step)
                    .collect();
                result.add(&suffix, &trace.project_ids(ids, &input, symbols));
            } else {
                result.add(&suffix, ids);
            }
        }
        known
    }
}

impl Trace {
    // Specialize symbolic parameter loans lazily. Even a very large array
    // parameter costs only the projections actually read by this function.
    fn project_ids(
        &mut self,
        ids: &Origins,
        steps: &[SourceStep],
        symbols: &dyn TypeLookup,
    ) -> Origins {
        if steps.is_empty() || !self.summarizing {
            return ids.clone();
        }
        ids.iter()
            .map(|&id| {
                let Some((source, mut ty)) = self.inputs.get(&id).cloned() else {
                    return id;
                };
                let mut source = source;
                let mut place = self.loans[id].place.clone();
                let indirect = place.projections.pop().unwrap();
                for step in steps {
                    ty = match (symbols.get_type(ty).unqualified(symbols), step) {
                        (CompileType::Unit(unit), Field(i)) if unit.variant.is_none() => {
                            unit.members[*i].member_type
                        }
                        (CompileType::List(list), Index(_)) => list.element_type,
                        _ => return id,
                    };
                    source.input.push(*step);
                    place.projections.push(projection(step));
                }
                if let Some(id) = self.projected.get(&source) {
                    return *id;
                }
                let next = self.loans.len();
                self.loans.push(Loan {
                    site: None,
                    place: place.project(indirect),
                    mutable: self.loans[id].mutable,
                    parents: Origins::new(),
                });
                self.projected.insert(source.clone(), next);
                self.inputs.insert(next, (source, ty));
                next
            })
            .collect()
    }
}
