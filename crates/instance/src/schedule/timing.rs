use std::sync::LazyLock;
use std::time::{Duration, Instant};

pub(super) struct Clock(Option<Instant>);

impl Clock {
    pub fn new() -> Self {
        static ENABLED: LazyLock<bool> =
            LazyLock::new(|| std::env::var_os("MLC_TIMINGS").as_deref() == Some("1".as_ref()));
        Self(ENABLED.then(Instant::now))
    }

    pub fn enabled(&self) -> bool {
        self.0.is_some()
    }

    pub fn now(&self) -> Duration {
        self.0.map_or(Duration::ZERO, |start| start.elapsed())
    }
}

#[derive(Default)]
pub(super) struct Workers {
    fork_sum: Duration,
    analyze_sum: Duration,
    first_end: Duration,
    last: (Duration, Duration, Duration),
}

impl Workers {
    pub fn collect(times: impl Iterator<Item = (Duration, Duration, Duration)>) -> Self {
        let mut stats = Self {
            first_end: Duration::MAX,
            ..Self::default()
        };
        for (start, forked, end) in times {
            stats.fork_sum += forked - start;
            stats.analyze_sum += end - forked;
            stats.first_end = stats.first_end.min(end);
            if end >= stats.last.2 {
                stats.last = (start, forked, end);
            }
        }
        stats
    }

    // Decompose the parallel interval along the last finishing worker.
    // Publication overlaps it. The remainder includes pool join and seed drop.
    pub fn report(
        self,
        prepared: Duration,
        seeded: Duration,
        parallel_done: Duration,
        (join, teardown): (Duration, Duration),
        commit: Duration,
        committed: bool,
    ) {
        use std::fmt::Write;
        let (start, forked, end) = self.last;
        let mut log = String::new();
        for (name, time) in [
            ("worker_batch", prepared),
            ("seed_fork", seeded - prepared),
            ("worker_start", start - seeded),
            ("fork", forked - start),
            ("analyze", end - forked),
            ("parallel_finish", parallel_done - end),
            ("join_worker", join),
            ("drop_worker", teardown),
            (
                if committed {
                    "commit_workers"
                } else {
                    "rollback"
                },
                commit,
            ),
            ("batch_tail", end - self.first_end),
            ("fork_sum", self.fork_sum),
            ("analyze_sum", self.analyze_sum),
        ] {
            writeln!(
                log,
                "[timing] instances.{name} {:.6} ms",
                time.as_secs_f64() * 1000.0
            )
            .unwrap();
        }
        eprint!("{log}");
    }
}
