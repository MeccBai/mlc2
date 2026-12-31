use mlc_builder::plan::{BuildPlan, TargetIndex};
use mlc_syntax::parser::out::{TempGlobalStmt, TempModule};
use std::collections::VecDeque;

// Budget speculative declaration publication in source bytes per callable.
// Many short bodies amortize the cost of forking the package over larger batches.
const TARGET_PER_WORKER: usize = 4 * 1024;
const MIN_COST: usize = 384;

pub(super) fn cost(module: &TempModule) -> usize {
    let mut bytes = 0usize;
    let mut bodies = 0usize;
    for (stmt, span) in module {
        if matches!(stmt, TempGlobalStmt::Func(_) | TempGlobalStmt::Interface(_)) {
            bytes += span.end - span.start;
            bodies += 1;
        }
    }
    if bodies == 0 {
        return TARGET_PER_WORKER / 2;
    }
    bytes.div_ceil(bodies).max(MIN_COST)
}

/// The build order already encodes signature dependencies. Body readiness
/// additionally depends on committed summaries, not on the depth of a target.
pub(super) struct Frontier {
    missing: Vec<usize>,
    consumers: Vec<Vec<TargetIndex>>,
    published: Vec<bool>,
    ready: VecDeque<TargetIndex>,
    cursor: usize,
    costs: Vec<usize>,
    pending: usize,
    target: usize,
}

impl Frontier {
    pub fn new(plan: &BuildPlan, workers: usize, costs: Vec<usize>) -> Self {
        let mut consumers = vec![vec![]; plan.targets.len()];
        let mut missing = vec![0; plan.targets.len()];
        for &id in &plan.order {
            let deps = &plan.targets[id.0].requires;
            missing[id.0] = deps.len();
            for dep in deps {
                consumers[dep.0].push(id);
            }
        }
        Self {
            missing,
            consumers,
            published: vec![false; plan.targets.len()],
            ready: VecDeque::new(),
            cursor: 0,
            costs,
            pending: 0,
            target: workers * TARGET_PER_WORKER + plan.order.len() * MIN_COST,
        }
    }

    /// Start workers as soon as we hit a dependent. Subsequent windows may
    /// span multiple chains. Bound speculative work on very deep graphs.
    pub fn reserve<'a>(&mut self, order: &'a [TargetIndex]) -> &'a [TargetIndex] {
        let start = self.cursor;
        while self.cursor < order.len() && self.pending < self.target {
            let id = order[self.cursor];
            if start == 0 && self.missing[id.0] != 0 {
                break;
            }
            // Admit the target crossing the budget, even for an oversized module.
            self.pending += self.costs[id.0];
            self.cursor += 1;
        }
        &order[start..self.cursor]
    }

    pub fn publish(&mut self, id: TargetIndex) {
        self.published[id.0] = true;
        if self.missing[id.0] == 0 {
            self.ready.push_back(id);
        }
    }

    pub fn require_ready(&self) {
        assert!(
            !self.ready.is_empty(),
            "build order contains a dependency cycle"
        );
    }

    pub fn pop_ready(&mut self) -> Option<TargetIndex> {
        let id = self.ready.pop_front()?;
        // Analysis can overlap publication. Release the actual target, since
        // consumers of independent chains may start out of reservation order.
        self.pending -= self.costs[id.0];
        Some(id)
    }

    pub fn complete(&mut self, id: TargetIndex) {
        for &consumer in &self.consumers[id.0] {
            self.missing[consumer.0] -= 1;
            if self.missing[consumer.0] == 0 && self.published[consumer.0] {
                self.ready.push_back(consumer);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_tracks_out_of_order_work_and_admits_oversized_targets() {
        let order = [0, 1, 2, 3].map(TargetIndex);
        let mut graph = Frontier {
            missing: vec![0; 4],
            consumers: vec![vec![]; 4],
            published: vec![false; 4],
            ready: VecDeque::new(),
            cursor: 0,
            costs: vec![1, 3, 2, 10],
            pending: 0,
            target: 4,
        };
        assert_eq!(graph.reserve(&order), &order[..2]);
        graph.publish(order[1]);
        assert_eq!(graph.pop_ready(), Some(order[1]));
        assert_eq!(graph.reserve(&order), &order[2..]);
        assert_eq!(graph.pending, 13);
    }

    #[test]
    fn independent_chains_do_not_wait_for_a_depth_barrier() {
        let root = tempfile::tempdir().unwrap();
        for (name, source) in [
            ("a", "export func a() {}"),
            ("b", "import a; export func b() {}"),
            ("c", "export func c() {}"),
            ("main", "import b; import c; func main() {}"),
        ] {
            std::fs::write(root.path().join(format!("{name}.mml")), source).unwrap();
        }
        let plan = super::super::test_support::plan(&root.path().join("main.mml"));
        let find = |name: &str| {
            plan.targets
                .iter()
                .find(|t| t.module_name == name)
                .unwrap()
                .id
        };
        let [a, b, c, main] = ["a", "b", "c", "main"].map(find);
        let mut costs = vec![1500; plan.targets.len()];
        costs[a.0] = 8192;
        costs[c.0] = 1100;
        let mut graph = Frontier::new(&plan, 1, costs);
        let order = [a, b, c, main];
        assert_eq!(graph.reserve(&order), &[a]);
        graph.publish(a);
        assert_eq!(graph.pop_ready(), Some(a));
        assert_eq!(graph.reserve(&order), &[b, c, main]);
        graph.complete(a);
        for id in [b, c, main] {
            graph.publish(id);
        }
        assert_eq!(graph.pop_ready(), Some(b));
        assert_eq!(graph.pop_ready(), Some(c));
        assert_eq!(graph.pending, 1500);
        graph.complete(c);
        assert_eq!(graph.pop_ready(), None);
        graph.complete(b);
        assert_eq!(graph.pop_ready(), Some(main));
    }
}
