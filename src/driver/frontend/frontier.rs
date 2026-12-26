use mlc_builder::plan::{BuildPlan, TargetIndex};
use std::collections::VecDeque;

/// The build order already encodes signature dependencies. Body readiness
/// additionally depends on committed summaries, not on the depth of a target.
pub(super) struct Frontier {
    missing: Vec<usize>,
    consumers: Vec<Vec<TargetIndex>>,
    published: Vec<bool>,
    ready: VecDeque<TargetIndex>,
    cursor: usize,
    window: usize,
}

impl Frontier {
    pub fn new(plan: &BuildPlan, width: usize) -> Self {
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
            window: width,
        }
    }

    /// Start workers as soon as we hit a dependent. Subsequent windows may
    /// span multiple chains. Bound speculative work on very deep graphs.
    pub fn reserve<'a>(&mut self, order: &'a [TargetIndex], completed: usize) -> &'a [TargetIndex] {
        let start = self.cursor;
        let limit = (completed + self.window).min(order.len());
        while self.cursor < limit {
            let id = order[self.cursor];
            if start == 0 && self.missing[id.0] != 0 {
                break;
            }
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
        self.ready.pop_front()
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
        let mut graph = Frontier::new(&plan, 3);
        let order = [a, b, c, main];
        assert_eq!(graph.reserve(&order, 0), &[a]);
        graph.publish(a);
        assert_eq!(graph.pop_ready(), Some(a));
        assert_eq!(graph.reserve(&order, 1), &[b, c, main]);
        graph.complete(a);
        for id in [b, c, main] {
            graph.publish(id);
        }
        assert_eq!(graph.pop_ready(), Some(b));
        assert_eq!(graph.pop_ready(), Some(c));
        graph.complete(c);
        assert_eq!(graph.pop_ready(), None);
        graph.complete(b);
        assert_eq!(graph.pop_ready(), Some(main));
    }
}
