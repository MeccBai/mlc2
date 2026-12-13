//! Dependency-driven workers scoped to one build plan.
use super::{BuildPlan, NodeResult, Target, TargetIndex};
use std::{
    collections::VecDeque,
    sync::{
        Condvar, Mutex, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
};

struct ReadyQueue {
    state: Mutex<State>,
    available: Condvar,
}

struct State {
    ready: VecDeque<TargetIndex>,
    running: usize,
    cancelled: bool,
}

impl ReadyQueue {
    fn take(&self) -> Option<Task<'_>> {
        let mut state = self.state.lock().unwrap();
        while !state.cancelled {
            if let Some(id) = state.ready.pop_front() {
                state.running += 1;
                return Some(Task { queue: self, id });
            }
            // Only a running task can make another node ready.
            if state.running == 0 {
                break;
            }
            state = self.available.wait(state).unwrap();
        }
        None
    }

    fn push(&self, id: TargetIndex) {
        self.state.lock().unwrap().ready.push_back(id);
        self.available.notify_one();
    }
}

// Keep the task counted as running through publication of every newly ready user.
// A panic must also wake parked peers so that thread::scope can propagate it.
struct Task<'a> {
    queue: &'a ReadyQueue,
    id: TargetIndex,
}

impl Drop for Task<'_> {
    fn drop(&mut self) {
        let mut state = self.queue.state.lock().unwrap();
        state.running -= 1;
        state.cancelled |= thread::panicking();
        if state.cancelled || (state.running == 0 && state.ready.is_empty()) {
            self.queue.available.notify_all();
        }
    }
}

pub(super) fn execute(
    plan: &BuildPlan,
    workers: usize,
    run: impl Fn(&Target, &[OnceLock<NodeResult>]) -> NodeResult + Sync,
) -> Vec<NodeResult> {
    let slots: Vec<_> = plan.targets.iter().map(|_| OnceLock::new()).collect();
    let remaining: Vec<_> = plan
        .targets
        .iter()
        .map(|target| AtomicUsize::new(target.requires.len()))
        .collect();
    let queue = ReadyQueue {
        state: Mutex::new(State {
            ready: plan
                .order
                .iter()
                .copied()
                .filter(|id| plan.targets[id.0].requires.is_empty())
                .collect(),
            running: 0,
            cancelled: false,
        }),
        available: Condvar::new(),
    };
    let worker = || {
        while let Some(task) = queue.take() {
            let target = &plan.targets[task.id.0];
            let result = run(target, &slots);
            slots[task.id.0].set(result).expect("node scheduled twice");
            for &user in &target.supers {
                // Only the final predecessor publishes the successor to the queue.
                if remaining[user.0].fetch_sub(1, Ordering::AcqRel) == 1 {
                    queue.push(user);
                }
            }
        }
    };
    thread::scope(|scope| {
        for _ in 1..workers.min(plan.targets.len()) {
            scope.spawn(worker);
        }
        worker();
    });
    slots
        .into_iter()
        .map(|slot| slot.into_inner().expect("incomplete dependency graph"))
        .collect()
}
