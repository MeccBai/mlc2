//! One host execution session. The caller owns the language-specific contract,
//! argument encoding, dependency discovery and interpretation of result bytes.
use super::{HOST, HOST_ABI, HostServices, Options, cache, host, platform, worker};
use mlc_builder::artifacts::{content_hash, semantic_hash};
use mlc_core::ast::symbols::active::{Active, Claim};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

/// The library and implementation fingerprint must identify immutable host code.
/// Identity includes the logical target, specialization and result contract.
pub struct HostCall<'a> {
    pub library: &'a Path,
    pub entry: &'a str,
    pub identity: &'a str,
    pub implementation: &'a str,
    pub args: &'a [u8],
    pub scratch: usize,
}

pub struct Execution<T> {
    pub value: T,
    pub log: Vec<u8>,
}

pub struct ExecutionEngine<T> {
    pub(super) root: PathBuf,
    timeout: Duration,
    report: fn(&[u8]),
    show_output: bool,
    jobs: Active<Job, Result<Output<T>, String>>,
}

#[derive(Clone, Hash, Eq, PartialEq)]
enum Job {
    Object(String),
    Link(String),
    Call(String, String),
}

#[derive(Clone)]
enum Output<T> {
    Object(Arc<host::Object>),
    Linked,
    Call(Arc<Execution<T>>),
}

impl<T: Clone> ExecutionEngine<T> {
    pub fn new(options: Options, report: fn(&[u8])) -> Self {
        Self {
            root: options.cache_root.join(HOST),
            timeout: options.max_time,
            show_output: options.show_output,
            report,
            jobs: Active::default(),
        }
    }
    // One wait graph for nested object compilation, linkage and execution.
    fn run_once(
        &self,
        key: Job,
        run: impl FnOnce() -> Result<Output<T>, String>,
    ) -> Result<Output<T>, String> {
        match self.jobs.claim(key) {
            Claim::Owner(owner) => {
                let value = run();
                owner.complete(value.clone());
                value
            }
            Claim::Ready(value) => value,
            Claim::Recursive(_) => Err("Cyclic CTFE module dependency".into()),
            Claim::Failed => Err("CTFE worker aborted".into()),
        }
    }
    fn worker(&self) -> Result<PathBuf, String> {
        worker::worker_path(&std::env::current_exe().map_err(|e| e.to_string())?)
    }
    pub(super) fn object(
        &self,
        key: &str,
        build: impl FnOnce() -> Result<Arc<host::Object>, String>,
    ) -> Result<Arc<host::Object>, String> {
        let Output::Object(obj) =
            self.run_once(Job::Object(key.into()), || build().map(Output::Object))?
        else {
            unreachable!()
        };
        Ok(obj)
    }

    pub(super) fn library(&self, key: &str) -> Result<PathBuf, String> {
        Ok(self
            .root
            .join("modules")
            .join(key)
            .join(platform::HostOs::current()?.library()))
    }

    pub(super) fn link(
        &self,
        key: &str,
        library: &Path,
        code: &[u8],
        services: &HostServices,
        prepare: impl FnOnce(&Path) -> Result<Vec<PathBuf>, String>,
    ) -> Result<(), String> {
        self.run_once(Job::Link(key.to_owned()), || {
            let dir = library.parent().unwrap();
            let platform = platform::HostOs::current()?;
            let digest = dir.join("library.hash");
            let object = dir.join(platform.object());
            if let Ok(bytes) = cache::read(library)
                && std::fs::read_to_string(&digest).ok().as_deref() == Some(&content_hash(&bytes))
                && cache::read(&object).is_ok_and(|v| v == code)
            {
                return Ok(Output::Linked);
            }
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            let staging = tempfile::tempdir_in(dir).map_err(|e| e.to_string())?;
            let dependencies = prepare(staging.path())?;
            let file = staging.path().join(platform.library());
            cache::atomic(&object, code)?;
            let worker = self.worker()?;
            platform.link(
                worker.parent().ok_or("Missing worker root")?,
                &object,
                &dependencies,
                &file,
                HOST,
                services,
            )?;
            let bytes = cache::read(&file)?;
            cache::atomic(library, &bytes)?;
            cache::atomic(&digest, content_hash(&bytes).as_bytes())?;
            Ok(Output::Linked)
        })?;
        Ok(())
    }

    /// A malformed payload (None) may be retried. A semantic rejection (Err)
    /// is final and must never be published or re-executed as a transport retry.
    pub fn execute(
        &self,
        call: HostCall<'_>,
        decode: impl Fn(&[u8]) -> Result<Option<T>, String>,
    ) -> Result<Arc<Execution<T>>, String> {
        self.execute_with(&call, decode, || {
            worker::execute(
                &self.worker()?,
                call.library,
                call.entry,
                call.args,
                call.scratch,
                self.timeout,
                self.report,
            )
        })
    }

    fn execute_with(
        &self,
        call: &HostCall<'_>,
        decode: impl Fn(&[u8]) -> Result<Option<T>, String>,
        mut run: impl FnMut() -> Result<(Vec<u8>, Vec<u8>), String>,
    ) -> Result<Arc<Execution<T>>, String> {
        let mut timing = mlc_builder::timing::Timer::new("ctfe");
        let slot = semantic_hash(&(
            HOST_ABI,
            call.identity,
            call.entry,
            call.scratch,
            content_hash(call.args),
        ))?;
        let job = Job::Call(slot.clone(), call.implementation.into());
        timing.mark("fingerprint");
        let Output::Call(result) = self.run_once(job, || {
            let cache =
                cache::ResultCache::new(&self.root, &slot, call.implementation, call.library);
            if let Some((bytes, log)) = cache.load()
                && let Some(value) = decode(&bytes)?
            {
                timing.mark("hit");
                return Ok(Output::Call(Arc::new(Execution { value, log })));
            }
            timing.mark("miss");
            for _ in 0..2 {
                let (bytes, log) = run()?;
                let decoded = decode(&bytes).inspect_err(|_| {
                    if !log.is_empty() {
                        (self.report)(&log)
                    }
                })?;
                if let Some(value) = decoded {
                    cache.publish(&bytes, &log)?;
                    return Ok(Output::Call(Arc::new(Execution { value, log })));
                }
            }
            Err("Invalid host result after retry".into())
        })?
        else {
            unreachable!()
        };
        if self.show_output && !result.log.is_empty() {
            (self.report)(&result.log)
        }
        Ok(result)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn shared_engine_reuses_verified_bytes_and_keeps_log_separate() {
        let tmp = tempfile::tempdir().unwrap();
        // Installed host libraries may live outside the invoking project's cache.
        let library = tmp.path().join("provider.dll");
        std::fs::write(&library, b"first").unwrap();
        let new_engine = || {
            ExecutionEngine::new(
                Options {
                    cache_root: tmp.path().join("cache"),
                    max_time: Duration::from_secs(3),
                    show_output: false,
                },
                |_| unreachable!(),
            )
        };
        let mut call = HostCall {
            identity: "generate",
            entry: "bridge",
            implementation: "one",
            library: &library,
            args: b"payload",
            scratch: 0,
        };
        let engine = new_engine();
        let count = AtomicUsize::new(0);
        let decode = |data: &[u8]| Ok(String::from_utf8(data.to_vec()).ok());
        let run = || {
            count.fetch_add(1, Ordering::SeqCst);
            Ok((b"func f() {}".to_vec(), b"created".to_vec()))
        };
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    let result = engine.execute_with(&call, decode, run).unwrap();
                    assert_eq!(result.value, "func f() {}");
                    assert_eq!(result.log, b"created");
                });
            }
        });
        assert_eq!(count.load(Ordering::SeqCst), 1);
        new_engine()
            .execute_with(&call, decode, || panic!("disk hit"))
            .unwrap();
        call.implementation = "two";
        engine.execute_with(&call, decode, run).unwrap();
        assert_eq!(count.load(Ordering::SeqCst), 2);
        call.args = b"other";
        let mut responses = [(vec![255], vec![]), (b"ok".to_vec(), vec![1])].into_iter();
        let result = engine
            .execute_with(&call, decode, || Ok(responses.next().unwrap()))
            .unwrap();
        assert_eq!(result.value, "ok");
        assert_eq!(result.log, vec![1]);
        call.args = b"invalid syntax";
        let mut attempts = 0;
        let rejected = engine.execute_with(
            &call,
            |_| Err("invalid source".into()),
            || {
                attempts += 1;
                Ok((vec![], vec![]))
            },
        );
        assert_eq!(rejected.err().unwrap(), "invalid source");
        assert_eq!(attempts, 1);
        call.args = b"failure";
        let failed = engine.execute_with(&call, decode, || Err("failed".into()));
        assert!(failed.is_err());
        new_engine().execute_with(&call, decode, run).unwrap();
        assert_eq!(count.load(Ordering::SeqCst), 3);
    }
}
