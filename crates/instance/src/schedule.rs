mod timing;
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
    fn join_worker(&mut self, view: &mut Self);
    fn commit_workers(&mut self, batch: Self) -> bool;
}

/// None requests serial execution. Results become visible only after commit.
pub fn parallel<B: Batch, J: Sync, R: Send, G>(
    jobs: &[J],
    package: &mut B,
    enter: impl Fn() -> G + Sync,
    analyze: impl Fn(&J, &mut B) -> R + Sync,
) -> Option<Vec<R>> {
    parallel_with(jobs, package, enter, analyze, None)
}

/// The coordinator can publish the next layer while workers analyze the
/// current one. Its output is speculative until the batch commits.
pub fn parallel_with<B: Batch, J: Sync, R: Send, G>(
    jobs: &[J],
    package: &mut B,
    enter: impl Fn() -> G + Sync,
    analyze: impl Fn(&J, &mut B) -> R + Sync,
    publish: Option<&mut (dyn FnMut(&mut B) + Send)>,
) -> Option<Vec<R>> {
    use rayon::prelude::*;
    if jobs.is_empty()
        || RESOLVING.get()
        || rayon::current_num_threads() < 2
        || (jobs.len() == 1 && publish.is_none())
    {
        return None;
    }
    let clock = timing::Clock::new();
    let workers = rayon::current_num_threads().min(jobs.len());
    let mut batch = package.worker_batch();
    let prepared = clock.now();
    let run = |seed: &B| {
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
                let start = clock.now();
                let mut view = seed.fork();
                let forked = clock.now();
                let mut output = Vec::new();
                let mut i = first;
                while let Some(job) = jobs.get(i) {
                    output.push((i, analyze(job, &mut view)));
                    i = cursor.fetch_add(1, Ordering::Relaxed);
                }
                Some((view, output, (start, forked, clock.now())))
            })
            .collect();
        results
    };
    let mut seeded = prepared;
    let results = if let Some(publish) = publish {
        let seed = batch.fork();
        seeded = clock.now();
        rayon::join(
            || {
                RESOLVING.set(true);
                let _resolving = Resolving;
                let _guard = enter();
                publish(&mut batch);
            },
            || run(&seed),
        )
        .1
    } else {
        run(&batch)
    };
    let parallel_done = clock.now();
    let stats = clock
        .enabled()
        .then(|| timing::Workers::collect(results.iter().map(|(_, _, times)| *times)));
    let mut ordered = Vec::with_capacity(jobs.len());
    let joining = clock.now();
    let mut teardown = std::time::Duration::ZERO;
    for (mut view, output, _) in results {
        batch.join_worker(&mut view);
        let merged = clock.now();
        drop(view);
        teardown += clock.now() - merged;
        ordered.extend(output);
    }
    let joined = clock.now();
    let committed = package.commit_workers(batch);
    if let Some(stats) = stats {
        stats.report(
            prepared,
            seeded,
            parallel_done,
            (joined - joining - teardown, teardown),
            clock.now() - joined,
            committed,
        );
    }
    if !committed {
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
        fn join_worker(&mut self, view: &mut Self) {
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
    fn next_signatures_overlap_a_single_body() {
        rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap()
            .install(|| {
                use std::sync::mpsc::channel;
                let (published, publication) = channel();
                let (started, body) = channel();
                let mut round = Round::default();
                let mut publish = move |batch: &mut Round| {
                    published.send(()).unwrap();
                    body.recv_timeout(std::time::Duration::from_secs(5))
                        .unwrap();
                    batch.count += 10;
                };
                let publication = std::sync::Mutex::new(publication);
                let result = parallel_with(
                    &[7],
                    &mut round,
                    || (),
                    |job, view| {
                        started.send(()).unwrap();
                        publication
                            .lock()
                            .unwrap()
                            .recv_timeout(std::time::Duration::from_secs(5))
                            .unwrap();
                        view.count += 1;
                        *job
                    },
                    Some(&mut publish),
                );
                assert_eq!(result, Some(vec![7]));
                assert_eq!(round.count, 11);
            });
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
