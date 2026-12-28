use super::*;

/// Keep each holder paired with exactly the loans that reach it.
#[derive(Clone, Default)]
#[cfg_attr(feature = "loop-study", derive(PartialEq))]
pub(super) struct Relation(pub(super) Vec<(Place, Origins)>);

impl Relation {
    pub(super) fn size(&self) -> usize {
        self.0.iter().map(|(_, ids)| ids.len()).sum()
    }
    pub(super) fn get(&self, place: &Place) -> Option<&Origins> {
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
#[cfg_attr(feature = "loop-study", derive(PartialEq))]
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
    fn entries(&self) -> impl Iterator<Item = (Option<&Place>, usize)> + '_ {
        self.direct.iter().map(|&id| (None, id)).chain(
            self.held
                .0
                .iter()
                .flat_map(|(p, ids)| ids.iter().map(move |&id| (Some(p), id))),
        )
    }
    pub(super) fn restrict(&mut self, mask: &Relation) {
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
                    Effect::Access(paths, write, span) => {
                        // All alternatives see the same successor demand.
                        for path in paths {
                            self.access(
                                &live,
                                &reserved,
                                &path.place,
                                path.via.map(|id| (id, path.holder.as_deref())),
                                *write,
                                *span,
                            )?;
                        }
                        for path in paths {
                            if let Some(id) = path.via {
                                if let Some(holder) = &path.holder {
                                    live.held.add(holder, &Origins::from([id]));
                                } else {
                                    live.direct.insert(id);
                                }
                            }
                        }
                    }
                    Effect::Call(args) => self.call_access(&mut live, &reserved, args)?,
                    Effect::Activate(ids, span) => {
                        for &id in ids {
                            self.access(
                                &live,
                                &reserved,
                                &self.loans[id].place,
                                Some((id, None)),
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
                            self.access(
                                &live,
                                &reserved,
                                &loan.place,
                                Some((id, None)),
                                exclusive,
                                *span,
                            )?;
                            live.direct.extend(&loan.may_parents);
                        }
                    }
                }
            }
            let Some((last, rest)) = node.prev.split_last() else {
                continue;
            };
            let mut propagate = |edge: &Edge, mut reaching: Demand| {
                if let Some(mask) = &edge.possible {
                    if let Some(condition) = edge.back {
                        self.generations.previous(condition, &mut reaching, mask);
                    } else {
                        reaching.restrict(mask);
                    }
                }
                if edge.back.is_some() || edge.from >= e {
                    let seen = back.entry(edge.from).or_default();
                    reaching.unseen(seen);
                }
                if !reaching.direct.is_empty() || !reaching.held.0.is_empty() {
                    use std::collections::btree_map::Entry;
                    match pending.entry(edge.from) {
                        Entry::Vacant(slot) => {
                            slot.insert(reaching);
                        }
                        Entry::Occupied(mut slot) => slot.get_mut().merge(reaching),
                    }
                }
            };
            for edge in rest {
                propagate(edge, live.clone());
            }
            propagate(last, live);
        }
        Ok(())
    }
    fn call_access(
        &self,
        live: &mut Demand,
        reserved: &Origins,
        args: &[Argument],
    ) -> Result<(), SafetyError> {
        // An access through a loan is normally authorized by that loan.
        // This does not authorize granting a second argument the same access.
        for (index, arg) in args.iter().enumerate() {
            for &id in arg.loans.iter().chain(&arg.stored) {
                let loan = &self.loans[id];
                for other in &args[..index] {
                    if other.loans.iter().chain(&other.stored).any(|&peer| {
                        let peer = &self.loans[peer];
                        (loan.mutable || peer.mutable) && loan.place.overlaps(&peer.place)
                    }) {
                        return Err(SafetyError {
                            kind: SafetyErrorKind::BorrowConflict,
                            span: arg.span,
                        });
                    }
                }
                self.access(
                    live,
                    reserved,
                    &loan.place,
                    Some((
                        id,
                        arg.holder.as_deref().filter(|_| arg.loans.contains(&id)),
                    )),
                    loan.mutable,
                    arg.span,
                )?;
            }
        }
        for arg in args {
            if let Some(holder) = &arg.holder {
                live.held.add(holder, &arg.loans);
            } else {
                live.direct.extend(&arg.loans);
            }
            live.direct.extend(&arg.stored);
        }
        Ok(())
    }

    fn access(
        &self,
        live: &Demand,
        reserved: &Origins,
        p: &Place,
        via: Option<(usize, Option<&Place>)>,
        write: bool,
        span: Span,
    ) -> Result<(), SafetyError> {
        for (holder, id) in live.entries() {
            let loan = &self.loans[id];
            if (!write && (!loan.mutable || reserved.contains(&id) || !p.overlaps(&loan.place)))
                || via.is_some_and(|(v, source)| {
                    if v != id {
                        // A precise scalar holder cannot hold both its incoming
                        // loans at once. Other holders remain independently live.
                        return (source.is_some() && source == holder)
                            || self.loans[v].must_parents.contains(&id)
                            || (holder.is_some()
                                && self.loans[v].must_parent_holder.as_deref() == holder
                                && self.loans[v].may_parents.contains(&id));
                    }
                    // Equality of two summaries alone is not proof of permission.
                    match loan.generation {
                        Generation::Current => true,
                        Generation::Earlier(_) => source.is_some() && source == holder,
                    }
                })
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
