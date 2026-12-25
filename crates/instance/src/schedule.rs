use std::sync::atomic::{AtomicUsize, Ordering};
// A worker holding an Active lease must not steal a task which can wait
// for that lease. A nested host compilation continues on this same worker.
thread_local! { static RESOLVING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
struct Resolving;
impl Drop for Resolving {
    fn drop(&mut self) {
        RESOLVING.set(false);
    }
}

/// Function passes share the caller's build pool. Never enter Rayon from
/// a resolving worker: stolen work could wait on its own active instance.
/// Outside a pool, avoid starting Rayon's global pool for a local pass.
pub fn parallelism(jobs: usize) -> usize {
    if jobs < 2 || RESOLVING.get() || rayon::current_thread_index().is_none() {
        1
    } else {
        rayon::current_num_threads().min(jobs)
    }
}

/// The host supplies the concrete arenas. A failed commit rolls them back.
pub trait Batch: Sized + Send + Sync {
    fn worker_batch(&self) -> Self;
    fn fork(&self) -> Self;
    fn join_worker(&mut self, view: Self);
    fn commit_workers(&mut self, batch: Self) -> bool;
}

/// None requests serial execution. Results become visible only after commit.
pub fn parallel<B: Batch, J: Sync, R: Send, G>(
    jobs: &[J],
    package: &mut B,
    enter: impl Fn() -> G + Sync,
    analyze: impl Fn(&J, &mut B) -> R + Sync,
) -> Option<Vec<R>> {
    use rayon::prelude::*;
    if jobs.len() < 2 || RESOLVING.get() {
        return None;
    }
    let workers = rayon::current_num_threads().min(jobs.len());
    if workers < 2 {
        return None;
    }
    let mut batch = package.worker_batch();
    let cursor = AtomicUsize::new(0);
    let results: Vec<_> = (0..workers)
        .into_par_iter()
        .filter_map(|_| {
            let first = cursor.fetch_add(1, Ordering::Relaxed);
            if first >= jobs.len() {
                return None;
            }
            RESOLVING.set(true);
            let _resolving = Resolving;
            let _guard = enter();
            let mut view = batch.fork();
            let mut output = Vec::new();
            let mut i = first;
            while let Some(job) = jobs.get(i) {
                output.push((i, analyze(job, &mut view)));
                i = cursor.fetch_add(1, Ordering::Relaxed);
            }
            Some((view, output))
        })
        .collect();
    let mut ordered = Vec::with_capacity(jobs.len());
    for (view, output) in results {
        batch.join_worker(view);
        ordered.extend(output);
    }
    if !package.commit_workers(batch) {
        return None;
    }
    ordered.sort_unstable_by_key(|(index, _)| *index);
    Some(ordered.into_iter().map(|(_, result)| result).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Round {
        count: usize,
        retry: bool,
    }

    impl Batch for Round {
        fn worker_batch(&self) -> Self {
            Self::default()
        }
        fn fork(&self) -> Self {
            Self::default()
        }
        fn join_worker(&mut self, view: Self) {
            self.count += view.count;
        }
        fn commit_workers(&mut self, batch: Self) -> bool {
            if self.retry {
                return false;
            }
            self.count += batch.count;
            true
        }
    }

    #[test]
    fn function_passes_respect_the_callers_pool() {
        assert_eq!(parallelism(5), 1);
        for threads in [1, 4] {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap()
                .install(|| {
                    assert_eq!(parallelism(0), 1);
                    assert_eq!(parallelism(1), 1);
                    assert_eq!(parallelism(2), threads.min(2));
                    assert_eq!(parallelism(10), threads);
                });
        }
    }

    #[test]
    fn retry_discards_results_and_nested_rounds_stay_serial() {
        rayon::ThreadPoolBuilder::new()
            .num_threads(3)
            .build()
            .unwrap()
            .install(|| {
                let jobs: Vec<_> = (0..64).collect();
                let mut round = Round {
                    retry: true,
                    count: 0,
                };
                let run = |round: &mut Round| {
                    parallel(
                        &jobs,
                        round,
                        || (),
                        |job, view| {
                            assert_eq!(parallelism(jobs.len()), 1);
                            assert!(parallel(&jobs, view, || unreachable!(), |_, _| ()).is_none());
                            view.count += 1;
                            *job
                        },
                    )
                };
                assert!(run(&mut round).is_none());
                assert_eq!(round.count, 0);
                round.retry = false;
                assert_eq!(run(&mut round).unwrap(), jobs);
                assert_eq!(round.count, jobs.len());
            });
    }
}
