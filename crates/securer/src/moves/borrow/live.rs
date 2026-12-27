use super::*;

/// Keep each holder paired with exactly the loans that reach it.
#[derive(Clone, Default)]
pub(super) struct Relation(pub(super) Vec<(Place, Origins)>);

impl Relation {
    pub(super) fn size(&self) -> usize {
        self.0.iter().map(|(_, ids)| ids.len()).sum()
    }
    fn get(&self, place: &Place) -> Option<&Origins> {
        self.0.iter().find(|(p, _)| p == place).map(|(_, ids)| ids)
    }
    pub(super) fn add(&mut self, place: &Place, ids: &Origins) {
        if ids.is_empty() {
            return;
        }
        if let Some((_, old)) = self.0.iter_mut().find(|(p, _)| p == place) {
            old.extend(ids);
        } else {
            self.0.push((place.clone(), ids.clone()));
        }
    }
    pub(super) fn merge(&mut self, other: Self) {
        for (p, ids) in other.0 {
            self.add(&p, &ids);
        }
    }
    fn retain(&mut self, mut keep: impl FnMut(&Place, usize) -> bool) {
        self.0.retain_mut(|(p, ids)| {
            ids.retain(|id| keep(p, *id));
            !ids.is_empty()
        });
    }
}

#[derive(Clone, Default)]
pub(super) struct Demand {
    pub(super) held: Relation,
    pub(super) direct: Origins,
}
impl Demand {
    fn merge(&mut self, other: Self) {
        self.direct.extend(other.direct);
        self.held.merge(other.held);
    }
    fn read(&mut self, read: &Self) {
        // Bind temporary uses (including dereferences) at their operand read.
        for (place, ids) in &read.held.0 {
            self.direct.retain(|id| !ids.contains(id));
            self.held.add(place, ids);
        }
        self.direct.extend(&read.direct);
    }
    fn store(&mut self, target: &Place) {
        // The RHS is consumed unconditionally. Retrace its temporary value
        // until its source reads or borrow creation, never the old target.
        self.held.0.retain(|(p, ids)| {
            if !p.restored_by(target) {
                return true;
            }
            self.direct.extend(ids);
            false
        });
    }
    fn ids(&self) -> impl Iterator<Item = usize> + '_ {
        self.direct
            .iter()
            .chain(self.held.0.iter().flat_map(|(_, ids)| ids))
            .copied()
    }
    fn restrict(&mut self, mask: &Relation) {
        self.held
            .retain(|p, id| mask.get(p).is_some_and(|ids| ids.contains(&id)));
    }
    fn unseen(&mut self, seen: &mut Self) {
        self.direct.retain(|id| seen.direct.insert(*id));
        self.held
            .retain(|p, id| !seen.held.get(p).is_some_and(|ids| ids.contains(&id)));
        for (p, ids) in &self.held.0 {
            seen.held.add(p, ids);
        }
    }
}
impl Trace {
    // Straight-line expressions consume their successor's set. Only joins and
    // loop backedges need to retain demand while other paths are visited.
    pub(super) fn backward(self) -> Result<(), SafetyError> {
        let mut pending = BTreeMap::<Expr, Demand>::new();
        let mut back = BTreeMap::<Expr, Demand>::new();
        let mut unseen = self.nodes.keys().rev().copied().peekable();
        while let Some(e) = unseen
            .peek()
            .copied()
            .max(pending.keys().next_back().copied())
        {
            if unseen.peek() == Some(&e) {
                unseen.next();
            }
            let node = &self.nodes[&e];
            let mut live = pending.remove(&e).unwrap_or_default();
            // Reservations never cross an ELIR expression boundary.
            let mut reserved = Origins::new();
            for effect in node.effects.iter().rev() {
                match effect {
                    Effect::Use(read) => live.read(read),
                    Effect::Store(target) => live.store(target),
                    Effect::Access(path, write, span) => {
                        self.access(&live, &reserved, &path.place, path.via, *write, *span)?;
                        live.direct.extend(path.via);
                    }
                    Effect::Activate(ids, span) => {
                        for &id in ids {
                            self.access(
                                &live,
                                &reserved,
                                &self.loans[id].place,
                                Some(id),
                                true,
                                *span,
                            )?;
                        }
                        reserved.extend(ids);
                    }
                    Effect::Borrow(ids, span) => {
                        live.direct.retain(|id| !ids.contains(id));
                        for &id in ids {
                            let loan = &self.loans[id];
                            let exclusive = loan.mutable && !reserved.remove(&id);
                            self.access(&live, &reserved, &loan.place, Some(id), exclusive, *span)?;
                            live.direct.extend(&loan.parents);
                        }
                    }
                }
            }
            for edge in &node.prev {
                let mut reaching = live.clone();
                if let Some(mask) = &edge.possible {
                    reaching.restrict(mask);
                }
                if edge.from >= e {
                    let seen = back.entry(edge.from).or_default();
                    reaching.unseen(seen);
                }
                if !reaching.direct.is_empty() || !reaching.held.0.is_empty() {
                    pending.entry(edge.from).or_default().merge(reaching);
                }
            }
        }
        Ok(())
    }
    fn access(
        &self,
        live: &Demand,
        reserved: &Origins,
        p: &Place,
        via: Option<usize>,
        write: bool,
        span: Span,
    ) -> Result<(), SafetyError> {
        for id in live.ids() {
            let loan = &self.loans[id];
            if (!write && (!loan.mutable || reserved.contains(&id) || !p.overlaps(&loan.place)))
                || via.is_some_and(|v| v == id || self.loans[v].parents.contains(&id))
            {
                continue;
            }
            if p.same_root(&loan.place)
                && p.projections
                    .iter()
                    .zip(&loan.place.projections)
                    .all(|(&a, &b)| a.may_match(b))
            {
                return Err(SafetyError {
                    kind: SafetyErrorKind::BorrowConflict,
                    span,
                });
            }
        }
        Ok(())
    }
}
