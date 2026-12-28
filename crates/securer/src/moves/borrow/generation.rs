//! A site has one current identity and a finite summary per enclosing loop.
//! Only back edges age loans. The edge mask stays in predecessor coordinates.
use super::*;

#[derive(Clone, Copy)]
#[cfg_attr(feature = "loop-study", derive(PartialEq))]
pub(super) enum Generation {
    Current,
    Earlier(usize),
}

#[derive(Default)]
#[cfg_attr(feature = "loop-study", derive(PartialEq))]
struct Loop {
    outer: Option<Expr>,
    created: Origins,
    aged: BTreeMap<usize, usize>,
}

#[derive(Default)]
#[cfg_attr(feature = "loop-study", derive(PartialEq))]
pub(super) struct Generations(BTreeMap<Expr, Loop>);

impl Generations {
    pub(super) fn aged(&self, condition: Expr, id: usize) -> usize {
        self.0[&condition].aged.get(&id).copied().unwrap_or(id)
    }
    pub(super) fn enter(&mut self, condition: Expr, outer: Option<Expr>) {
        self.0.entry(condition).or_default().outer = outer;
    }

    pub(super) fn register(&mut self, mut condition: Expr, id: usize) {
        loop {
            let scope = self.0.get_mut(&condition).unwrap();
            if !scope.created.insert(id) {
                break;
            }
            let Some(outer) = scope.outer else { break };
            condition = outer;
        }
    }

    pub(super) fn previous(&self, condition: Expr, demand: &mut Demand, mask: &Relation) {
        let aged = &self.0[&condition].aged;
        if aged.is_empty() {
            demand.restrict(mask);
            return;
        }
        // Both a carried value and a fresh one can reach the same Earlier
        // identity. Take the preimage separately for each holder.
        for (holder, ids) in &mut demand.held.0 {
            *ids = mask
                .get(holder)
                .into_iter()
                .flatten()
                .copied()
                .filter(|id| ids.contains(aged.get(id).unwrap_or(id)))
                .collect();
        }
        demand.held.0.retain(|(_, ids)| !ids.is_empty());
        if !demand.direct.is_empty() {
            let after = std::mem::take(&mut demand.direct);
            demand
                .direct
                .extend(after.iter().filter(|id| !aged.contains_key(id)));
            for (&from, &to) in aged {
                if after.contains(&to) {
                    demand.direct.insert(from);
                }
            }
        }
    }
}

impl Trace {
    pub(super) fn advance(&mut self, condition: Expr, state: &mut State, solver: Solver) {
        state.restrict_edges();
        for edge in &mut state.tails {
            edge.back = Some(condition);
        }
        if solver != Solver::Queue {
            self.prepare_ages(condition);
        }
        let aged = &self.generations.0[&condition].aged;
        if aged.is_empty() {
            return;
        }
        let age = |id: &usize| aged.get(id).copied().unwrap_or(*id);
        for (_, ids) in &mut state.slots {
            *ids = ids.iter().map(age).collect();
        }
        state.expired = state.expired.iter().map(age).collect();
    }

    pub(super) fn prepare_ages(&mut self, condition: Expr) {
        let scope = self.generations.0.get_mut(&condition).unwrap();
        if scope.created.is_empty() {
            return;
        }

        // Allocate all identities before translating parent links. An inner
        // loop's summary and current loan age to the same outer summary.
        let first_new = self.loans.len();
        let mut nested = Vec::new();
        for &id in &scope.created {
            if scope.aged.contains_key(&id) {
                continue;
            }
            let old = match self.loans[id].generation {
                Generation::Earlier(site) => scope.aged[&site],
                Generation::Current => {
                    let mut history = self.loans[id].clone();
                    history.generation = Generation::Earlier(id);
                    history.must_parent_holder = None;
                    let next = self.loans.len();
                    self.loans.push(history);
                    nested.push(next);
                    next
                }
            };
            scope.aged.insert(id, old);
        }
        let age = |id: &usize| scope.aged.get(id).copied().unwrap_or(*id);
        for (&id, &old) in &scope.aged {
            let translate = |parents: &Origins| -> Origins {
                parents.iter().map(age).filter(|&p| p != old).collect()
            };
            let may = translate(&self.loans[id].may_parents);
            let must = translate(&self.loans[id].must_parents);
            // Current sites precede their nested summaries in the ordered map.
            // Seed a new history once, before intersecting further alternatives.
            if old >= first_new && matches!(self.loans[id].generation, Generation::Current) {
                self.loans[old].may_parents = may;
                self.loans[old].must_parents = must;
            } else if self.loans[old].merge_parents(may, &must) {
                self.parent_revision += 1;
            }
        }
        if let Some(outer) = scope.outer {
            for id in nested {
                self.generations.register(outer, id);
            }
        }
    }
}
