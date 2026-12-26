//! Optional process-wide limit on concurrent artifact publishers. No permit
//! may span a dependency notification or a call into the Rayon scheduler.
use std::{
    num::NonZeroUsize,
    sync::{Condvar, LazyLock, Mutex},
};

pub(super) struct Gate {
    available: Mutex<usize>,
    wake: Condvar,
}

pub(super) struct Permit<'a>(&'a Gate);

pub(super) fn configured() -> Result<Option<&'static Gate>, String> {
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

#[cfg(test)]
mod tests {
    use super::*;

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
