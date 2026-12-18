//! Publish ready nodes directly into the build pool. No worker waits for
//! dependencies: the last predecessor schedules its newly ready consumers.
use super::{BuildPlan, NodeResult, Target, TargetIndex};
use std::sync::{
    OnceLock,
    atomic::{AtomicUsize, Ordering},
};

struct Graph<'a, F> {
    plan: &'a BuildPlan,
    remaining: Vec<AtomicUsize>,
    slots: Vec<OnceLock<NodeResult>>,
    run: &'a F,
}
impl<F> Graph<'_, F>
where
    F: Fn(&Target, &[OnceLock<NodeResult>]) -> NodeResult + Sync,
{
    fn submit<'s>(&'s self, scope: &rayon::Scope<'s>, id: TargetIndex) {
        scope.spawn(move |scope| {
            let target = &self.plan.targets[id.0];
            let result = (self.run)(target, &self.slots);
            self.slots[id.0].set(result).expect("node scheduled twice");
            for &user in &target.supers {
                if self.remaining[user.0].fetch_sub(1, Ordering::AcqRel) == 1 {
                    self.submit(scope, user);
                }
            }
        });
    }

    fn dispatch(&self) {
        rayon::scope(|scope| {
            for &id in &self.plan.order {
                if self.plan.targets[id.0].requires.is_empty() {
                    self.submit(scope, id);
                }
            }
        })
    }
}

pub(super) fn execute(
    plan: &BuildPlan,
    workers: usize,
    run: impl Fn(&Target, &[OnceLock<NodeResult>]) -> NodeResult + Sync,
) -> Vec<NodeResult> {
    let graph = Graph {
        plan,
        run: &run,
        remaining: plan
            .targets
            .iter()
            .map(|t| AtomicUsize::new(t.requires.len()))
            .collect(),
        slots: plan.targets.iter().map(|_| OnceLock::new()).collect(),
    };
    if workers == 1 || plan.targets.len() <= 1 {
        for &id in &plan.order {
            let result = run(&plan.targets[id.0], &graph.slots);
            graph.slots[id.0].set(result).expect("node scheduled twice");
        }
    } else if rayon::current_thread_index().is_some() {
        graph.dispatch();
    } else {
        // Standalone library callers may not have installed a build pool.
        rayon::ThreadPoolBuilder::new()
            .num_threads(workers.min(plan.targets.len()))
            .build()
            .expect("object worker pool")
            .install(|| graph.dispatch());
    }
    graph
        .slots
        .into_iter()
        .map(|slot| slot.into_inner().expect("incomplete dependency graph"))
        .collect()
}
