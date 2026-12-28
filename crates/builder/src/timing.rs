//! Opt-in wall-clock intervals. Child groups are included in their parent.
use std::{
    sync::{
        LazyLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

pub(crate) static ENABLED: LazyLock<bool> =
    LazyLock::new(|| std::env::var_os("MLC_TIMINGS").as_deref() == Some("1".as_ref()));

pub struct Timer<'a> {
    group: &'a str,
    start: Option<Instant>,
}

/// Sum disjoint intervals across batches without printing in the hot loop.
/// Stages can overlap with each other, so these are not additive build times.
#[derive(Default)]
pub struct Accumulator {
    nanos: AtomicU64,
}

impl Accumulator {
    #[must_use]
    pub fn start(&self) -> impl Drop + '_ {
        struct Interval<'a>(&'a Accumulator, Option<Instant>);
        impl Drop for Interval<'_> {
            fn drop(&mut self) {
                if let Some(start) = self.1 {
                    self.0
                        .nanos
                        .fetch_add(start.elapsed().as_nanos() as u64, Ordering::Relaxed);
                }
            }
        }
        Interval(self, ENABLED.then(Instant::now))
    }
}

impl<'a> Timer<'a> {
    pub fn enabled(&self) -> bool {
        self.start.is_some()
    }

    pub fn record(&self, stage: &str, total: &Accumulator) {
        if self.start.is_some() {
            let ms = total.nanos.load(Ordering::Relaxed) as f64 / 1_000_000.0;
            eprintln!("[timing] {}.{stage} {ms:.3} ms", self.group);
        }
    }

    pub fn new(group: &'a str) -> Self {
        Self {
            group,
            start: ENABLED.then(Instant::now),
        }
    }

    pub fn elapsed(&self, stage: &str) {
        if let Some(start) = self.start {
            let ms = start.elapsed().as_secs_f64() * 1000.0;
            eprintln!("[timing] {}.{stage} {ms:.3} ms", self.group);
        }
    }

    pub fn mark(&mut self, stage: &str) {
        self.elapsed(stage);
        if let Some(start) = &mut self.start {
            *start = Instant::now();
        }
    }
}
