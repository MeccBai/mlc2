//! Opt-in wall-clock intervals. Child groups are included in their parent.
use std::{sync::LazyLock, time::Instant};

pub(crate) static ENABLED: LazyLock<bool> =
    LazyLock::new(|| std::env::var_os("MLC_TIMINGS").as_deref() == Some("1".as_ref()));

pub struct Timer<'a> {
    group: &'a str,
    start: Option<Instant>,
}

impl<'a> Timer<'a> {
    pub fn new(group: &'a str) -> Self {
        Self {
            group,
            start: ENABLED.then(Instant::now),
        }
    }

    pub fn mark(&mut self, stage: &str) {
        if let Some(start) = &mut self.start {
            let ms = start.elapsed().as_secs_f64() * 1000.0;
            eprintln!("[timing] {}.{stage} {ms:.3} ms", self.group);
            *start = Instant::now();
        }
    }
}
