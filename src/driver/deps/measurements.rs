use super::{content_hash, read_bytes};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub(super) struct Measurements {
    pub directories: Metric,
    pub metadata: Metric,
    pub read: Metric,
    rehash: Metric,
}

impl Measurements {
    pub fn new(enabled: bool) -> Self {
        let metric = || Metric(enabled.then(Stats::default));
        Self {
            directories: metric(),
            metadata: metric(),
            read: metric(),
            rehash: metric(),
        }
    }

    pub fn hash(&mut self, path: &Path) -> Result<Option<String>, String> {
        let bytes = self.read.measure(path, || read_bytes(path))?;
        Ok(bytes.map(|bytes| self.rehash.measure(path, || content_hash(&bytes))))
    }

    pub fn report(&self) {
        for (name, metric) in [
            ("directory_metadata", &self.directories),
            ("metadata", &self.metadata),
            ("read", &self.read),
            ("rehash", &self.rehash),
        ] {
            if let Some(stats) = &metric.0 {
                eprintln!(
                    "[timing] commit.{name} {:.3} ms count={} max={:.3} ms path={}",
                    stats.total.as_secs_f64() * 1000.0,
                    stats.count,
                    stats.max.as_secs_f64() * 1000.0,
                    stats.path.display(),
                );
            }
        }
    }
}

pub(super) struct Metric(Option<Stats>);

#[derive(Default)]
struct Stats {
    count: usize,
    total: Duration,
    max: Duration,
    path: PathBuf,
}

impl Metric {
    pub fn measure<T>(&mut self, path: &Path, operation: impl FnOnce() -> T) -> T {
        let Some(stats) = &mut self.0 else {
            return operation();
        };
        let start = Instant::now();
        let result = operation();
        let elapsed = start.elapsed();
        stats.total += elapsed;
        if stats.count == 0 || elapsed > stats.max {
            stats.max = elapsed;
            path.clone_into(&mut stats.path);
        }
        stats.count += 1;
        result
    }
}
