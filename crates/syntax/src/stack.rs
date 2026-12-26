//! Worker-only stack exhaustion diagnostics. Library users do not install a handler.
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    sync::OnceLock,
};

type Handler = dyn Fn(&Path, &str) + Send + Sync;
static HANDLER: OnceLock<Box<Handler>> = OnceLock::new();
const RESERVE: usize = 256 * 1024;

pub fn install(handler: impl Fn(&Path, &str) + Send + Sync + 'static) {
    assert!(HANDLER.set(Box::new(handler)).is_ok());
}

thread_local! {
    static SOURCE: RefCell<PathBuf> = const { RefCell::new(PathBuf::new()) };
}

pub(crate) fn current_source() -> PathBuf {
    SOURCE.with_borrow(Clone::clone)
}

pub fn with_source<T>(path: &Path, parse: impl FnOnce() -> T) -> T {
    struct Restore(PathBuf);
    impl Drop for Restore {
        fn drop(&mut self) {
            SOURCE.replace(std::mem::take(&mut self.0));
        }
    }
    let _restore = Restore(SOURCE.replace(path.to_owned()));
    parse()
}

#[inline]
fn low() -> bool {
    HANDLER.get().is_some() && stacker::remaining_stack().is_some_and(|n| n < RESERVE)
}

#[cold]
fn exhausted(file: &Path, phase: &str) -> ! {
    // Only the first failing target may flush the worker's JSON response.
    static EXIT: std::sync::Once = std::sync::Once::new();
    EXIT.call_once(|| {
        HANDLER.get().unwrap()(file, phase);
        std::process::exit(1)
    });
    unreachable!()
}

pub(crate) fn syntax() {
    if low() {
        SOURCE.with_borrow(|file| exhausted(file, "syntax parsing"));
    }
}

pub fn instantiation(file: &str) {
    if low() {
        exhausted(Path::new(file), "generic instantiation");
    }
}
