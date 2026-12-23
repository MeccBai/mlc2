use super::*;

impl Trace {
    // Straight-line expressions consume their successor's set. Only joins and
    // loop backedges need to retain demand while other paths are visited.
    pub(super) fn backward(self) -> Result<(), SafetyError> {
        let mut pending = BTreeMap::<Expr, Origins>::new();
        let mut back = BTreeMap::<Expr, Origins>::new();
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
                    Effect::Use(ids) => live.extend(ids),
                    Effect::Access(path, write, span) => {
                        self.access(&live, &reserved, &path.place, path.via, *write, *span)?;
                        live.extend(path.via);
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
                        live.retain(|id| !ids.contains(id));
                        for &id in ids {
                            let loan = &self.loans[id];
                            let exclusive = loan.mutable && !reserved.remove(&id);
                            self.access(&live, &reserved, &loan.place, Some(id), exclusive, *span)?;
                            live.extend(&loan.parents);
                        }
                    }
                }
            }
            for edge in &node.prev {
                let mut reaching = live.clone();
                if let Some(mask) = &edge.possible {
                    reaching.retain(|i| mask.contains(i));
                }
                if edge.from >= e {
                    let seen = back.entry(edge.from).or_default();
                    reaching.retain(|i| seen.insert(*i));
                }
                if !reaching.is_empty() {
                    pending.entry(edge.from).or_default().extend(reaching);
                }
            }
        }
        Ok(())
    }
    fn access(
        &self,
        live: &Origins,
        reserved: &Origins,
        p: &Place,
        via: Option<usize>,
        write: bool,
        span: Span,
    ) -> Result<(), SafetyError> {
        for &id in live {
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
