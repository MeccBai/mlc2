//! The last metadata publisher schedules each consumer. Object generation
//! and cache publication can continue until the scoped build pool drains.
use super::{BuildPlan, Nextable, NodeResult, Target, TargetIndex, batch::Batches};
use std::sync::{
    OnceLock,
    atomic::{AtomicUsize, Ordering},
};

struct Graph<'a, F> {
    plan: &'a BuildPlan,
    batches: Option<&'a Batches<'a>>,
    remaining: Vec<AtomicUsize>,
    nextable: Vec<OnceLock<Nextable>>,
    linkable: Vec<OnceLock<NodeResult>>,
    run: &'a F,
}
impl<F> Graph<'_, F>
where
    F: Fn(&Target, &[OnceLock<Nextable>], &mut dyn FnMut(Nextable)) -> NodeResult + Sync,
{
    fn run_node(
        &self,
        id: TargetIndex,
        release: impl Fn(&Target),
    ) -> Option<(&Batches<'_>, usize)> {
        let target = &self.plan.targets[id.0];
        let metadata = &self.nextable[id.0];
        let result = (self.run)(target, &self.nextable, &mut |state| {
            assert!(metadata.set(state).is_ok(), "metadata published twice");
            release(target);
        });
        assert!(metadata.get().is_some(), "missing metadata publication");
        let succeeded = result.succeeded();
        self.linkable[id.0]
            .set(result)
            .expect("node scheduled twice");
        if succeeded {
            let batches = self.batches?;
            Some((batches, batches.ready(id.0)?))
        } else {
            None
        }
    }

    fn submit<'s>(&'s self, scope: &rayon::Scope<'s>, id: TargetIndex) {
        scope.spawn(move |scope| {
            if let Some((batches, group)) = self.run_node(id, |target| {
                for &user in &target.supers {
                    if self.remaining[user.0].fetch_sub(1, Ordering::AcqRel) == 1 {
                        self.submit(scope, user);
                    }
                }
            }) {
                scope.spawn(move |_| batches.emit(group, &self.linkable));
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
    batches: Option<&Batches>,
    run: impl Fn(&Target, &[OnceLock<Nextable>], &mut dyn FnMut(Nextable)) -> NodeResult + Sync,
) -> Vec<NodeResult> {
    let graph = Graph {
        plan,
        batches,
        run: &run,
        remaining: plan
            .targets
            .iter()
            .map(|t| AtomicUsize::new(t.requires.len()))
            .collect(),
        nextable: plan.targets.iter().map(|_| OnceLock::new()).collect(),
        linkable: plan.targets.iter().map(|_| OnceLock::new()).collect(),
    };
    if workers == 1 || plan.targets.len() <= 1 {
        for &id in &plan.order {
            if let Some((batches, group)) = graph.run_node(id, |_| {}) {
                batches.emit(group, &graph.linkable);
            }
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
        .linkable
        .into_iter()
        .map(|slot| slot.into_inner().expect("incomplete dependency graph"))
        .collect()
}

#[cfg(test)]
#[test]
fn consumer_can_start_before_provider_finishes_and_late_failure_survives() {
    use crate::plan::ImportResolver;
    use std::{
        fs,
        sync::{Mutex, mpsc},
        time::Duration,
    };

    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.mml");
    fs::write(&entry, "import leaf; func main() {}").unwrap();
    fs::write(dir.path().join("leaf.mml"), "export func leaf() {}").unwrap();
    let plan = BuildPlan::discover(&entry, &ImportResolver { lib_dirs: vec![] }).unwrap();
    let leaf = plan.targets[plan.entry.0].requires[0];
    let (started, signal) = mpsc::channel();
    let signal = Mutex::new(signal);
    let results = execute(&plan, 2, None, |target, slots, publish| {
        if target.id == leaf {
            publish(Nextable::Builtin);
            signal
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .expect("downstream task waited for object publication");
            NodeResult::Failed {
                file: target.file.clone(),
                error: "late emission error".into(),
            }
        } else {
            assert!(matches!(slots[leaf.0].get(), Some(Nextable::Builtin)));
            started.send(()).unwrap();
            publish(Nextable::Builtin);
            NodeResult::Builtin
        }
    });
    assert!(matches!(results[leaf.0], NodeResult::Failed { .. }));
    assert!(matches!(results[plan.entry.0], NodeResult::Builtin));
}
