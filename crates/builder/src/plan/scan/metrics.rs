//! Elapsed time per task, summed across workers. Only the outer scan timer
//! measures wall time. Do not sum these totals with the outer timer.
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Counter(AtomicU64);

impl Counter {
    pub fn start(&self) -> Option<Instant> {
        crate::timing::ENABLED.then(Instant::now)
    }

    pub fn record(&self, start: Option<Instant>) {
        if let Some(start) = start {
            self.add(start.elapsed());
        }
    }

    pub fn add(&self, elapsed: Duration) {
        self.0.fetch_add(elapsed.as_nanos() as u64, Relaxed);
    }

    pub fn measure<T>(&self, work: impl FnOnce() -> T) -> T {
        let start = self.start();
        let result = work();
        self.record(start);
        result
    }
}

#[derive(Default)]
pub(super) struct Metrics {
    pub read: Counter,
    pub cache_read: Counter,
    pub lex: Counter,
    pub resolve: Counter,
    pub parse: Counter,
    pub cache_publish: Counter,
    pub stems: Counter,
}

impl Metrics {
    pub fn report(&self) {
        if !*crate::timing::ENABLED {
            return;
        }
        for (name, counter) in [
            ("read", &self.read),
            ("cache_read", &self.cache_read),
            ("lex", &self.lex),
            ("resolve", &self.resolve),
            ("parse", &self.parse),
            ("cache_publish", &self.cache_publish),
            ("stems", &self.stems),
        ] {
            let ms = counter.0.load(Relaxed) as f64 / 1e6;
            eprintln!("[timing] scan_sum.{name} {ms:.3} ms");
        }
    }
}
