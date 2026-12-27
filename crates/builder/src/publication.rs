//! Bounded publication for owned payloads and scoped preparation for borrowed data.
//! Workers must never call back into the build DAG while holding an IO permit.
use std::{
    num::NonZeroUsize,
    sync::{Arc, Condvar, LazyLock, Mutex, mpsc},
};

pub(crate) struct Gate {
    available: Mutex<usize>,
    wake: Condvar,
}

pub(crate) struct Permit<'a>(&'a Gate);

pub(crate) fn configured() -> Result<Option<&'static Gate>, String> {
    static GATE: LazyLock<Result<Option<Gate>, String>> = LazyLock::new(|| {
        std::env::var_os("MLC_IO_JOBS")
            .map(|raw| {
                let count = raw
                    .to_str()
                    .and_then(|s| s.parse::<NonZeroUsize>().ok())
                    .ok_or_else(|| "MLC_IO_JOBS must be a positive integer".to_owned())?;
                Ok(Gate::new(count))
            })
            .transpose()
    });
    GATE.as_ref().map(Option::as_ref).map_err(Clone::clone)
}

impl Gate {
    fn new(count: NonZeroUsize) -> Self {
        Self {
            available: Mutex::new(count.get()),
            wake: Condvar::new(),
        }
    }

    pub fn acquire(&self) -> Permit<'_> {
        let mut available = self
            .wake
            .wait_while(self.available.lock().unwrap(), |n| *n == 0)
            .unwrap();
        *available -= 1;
        Permit(self)
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        *self.0.available.lock().unwrap() += 1;
        self.0.wake.notify_one();
    }
}

/// A borrowed preparation step may overlap independent work. Both finish before
/// their caller can commit the resulting snapshot, even if one returns an error.
pub fn prepare_while<A: Send, B: Send>(
    work: impl FnOnce() -> A + Send,
    prepare: impl FnOnce() -> B + Send,
) -> (A, B) {
    rayon::join(work, prepare)
}

type Job = Box<dyn FnOnce() + Send>;
type Published = Result<(), String>;

// Keep the disk queue separate from Rayon. A full queue applies backpressure
// without depending on any blocked build worker to free capacity.
fn publishers() -> Result<&'static mpsc::SyncSender<Job>, String> {
    static POOL: LazyLock<Result<mpsc::SyncSender<Job>, String>> = LazyLock::new(|| {
        let workers = std::thread::available_parallelism()
            .map_err(|e| e.to_string())?
            .get()
            .min(4);
        let (sender, receiver) = mpsc::sync_channel::<Job>(workers * 128);
        let receiver = Arc::new(Mutex::new(receiver));
        for i in 0..workers {
            let queue = receiver.clone();
            std::thread::Builder::new()
                .name(format!("mlc-publish-{i}"))
                .spawn(move || {
                    loop {
                        let next = queue.lock().unwrap().recv();
                        match next {
                            Ok(job) => job(),
                            Err(_) => break,
                        }
                    }
                })
                .map_err(|e| format!("Cannot start cache publisher: {e}"))?;
        }
        Ok(sender)
    });
    POOL.as_ref().map_err(Clone::clone)
}

/// Per-build fence. The shared pool starts only on the first actual write.
#[must_use = "finish publication before committing the dependency snapshot"]
pub struct Batch {
    gate: Option<&'static Gate>,
    pending: Mutex<Vec<mpsc::Receiver<Published>>>,
}

impl Batch {
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            gate: configured()?,
            pending: Mutex::default(),
        })
    }

    pub fn submit(&self, work: impl FnOnce() -> Published + Send + 'static) -> Published {
        let pool = publishers()?;
        let (tx, rx) = mpsc::channel();
        let gate = self.gate;
        pool.send(Box::new(move || {
            let _permit = gate.map(Gate::acquire);
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
                .unwrap_or_else(|_| Err("Internal error: cache publisher panicked".into()));
            tx.send(result)
                .expect("publication fence dropped before completion");
        }))
        .map_err(|_| "Cache publication queue disconnected")?;
        self.pending.lock().unwrap().push(rx);
        Ok(())
    }

    fn drain(&mut self) -> Published {
        let mut errors = Vec::new();
        for task in self.pending.get_mut().unwrap().drain(..) {
            match task.recv() {
                Ok(Ok(())) => (),
                Ok(Err(e)) => errors.push(e),
                Err(e) => errors.push(format!("Cache publisher disconnected: {e}")),
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            errors.sort();
            Err(errors.join("\n"))
        }
    }

    pub fn finish(mut self) -> Published {
        self.drain()
    }
}

impl Drop for Batch {
    fn drop(&mut self) {
        // Early return from a failed build must not leave writers racing a retry.
        if let Err(error) = self.drain() {
            eprintln!("Cache publication failed during build cleanup: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_publication_drains_the_whole_batch() {
        let batch = Batch::new().unwrap();
        let (signal, done) = mpsc::channel();
        batch.submit(|| Err("failed write".into())).unwrap();
        batch
            .submit(move || {
                signal.send(()).unwrap();
                Ok(())
            })
            .unwrap();
        assert_eq!(batch.finish().unwrap_err(), "failed write");
        done.try_recv().unwrap();
    }

    #[test]
    fn dropping_failed_build_waits_for_pending_writes() {
        let batch = Batch::new().unwrap();
        let (signal, done) = mpsc::channel();
        batch
            .submit(move || {
                signal.send(()).unwrap();
                Ok(())
            })
            .unwrap();
        drop(batch);
        done.try_recv().unwrap();
    }

    #[test]
    fn publisher_slots_are_released_on_error() {
        let gate = Gate::new(NonZeroUsize::new(2).unwrap());
        let first = gate.acquire();
        let failed = || -> Result<(), ()> {
            let _second = gate.acquire();
            assert_eq!(*gate.available.lock().unwrap(), 0);
            Err(())
        };
        assert!(failed().is_err());
        assert_eq!(*gate.available.lock().unwrap(), 1);
        drop(first);
        assert_eq!(*gate.available.lock().unwrap(), 2);
    }
}
