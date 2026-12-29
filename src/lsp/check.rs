//! Check saved sources off the protocol thread. A pending edit invalidates
//! the running result but never launches a second worker for the same project.
use super::{Stamp, positions, stamp};
use mlc_builder::project::ProjectFile;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Command,
    thread::JoinHandle,
    time::{Duration, Instant},
};

const DEBOUNCE: Duration = Duration::from_millis(300);
const DEFAULT_INTERVAL: u32 = 60;

#[derive(Deserialize)]
struct Report {
    diagnostics: Vec<Diagnostic>,
    success: bool,
}
#[derive(Deserialize)]
struct Diagnostic {
    severity: String,
    message: String,
    file: Option<PathBuf>,
    span: Option<Span>,
}
#[derive(Deserialize)]
struct Span {
    start: usize,
    end: usize,
}

type Items = HashMap<PathBuf, Vec<Value>>;

fn check(key: &Path, standalone_library: bool) -> Result<Items, String> {
    let path = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .with_file_name(format!("mlc-build{}", mlc_manifest::EXE_SUFFIX));
    let mut cmd = Command::new(path);
    cmd.args(["check", "--json"]);
    if key.is_dir() {
        cmd.current_dir(key);
    } else {
        cmd.current_dir(key.parent().unwrap()).arg(key);
        if standalone_library {
            cmd.args(["--type", "static"]);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let output = cmd
        .output()
        .map_err(|e| format!("Cannot launch mlc check: {e}"))?;
    let report: Report = serde_json::from_slice(&output.stdout).map_err(|e| {
        format!(
            "Invalid mlc check response ({e}): {}",
            String::from_utf8_lossy(&output.stderr)
        )
    })?;
    if !report.success && report.diagnostics.is_empty() {
        return Err(format!(
            "mlc check failed without diagnostics ({})",
            output.status
        ));
    }
    let mut sources = HashMap::new();
    let mut items = Items::new();
    for d in report.diagnostics {
        let file = match d.file {
            Some(path) => path.canonicalize().unwrap_or(path),
            None => key.to_owned(),
        };
        let range = if let Some(span) = d.span {
            let text = sources
                .entry(file.clone())
                .or_insert_with(|| std::fs::read_to_string(&file));
            let text = text
                .as_ref()
                .map_err(|e| format!("{}: {e}", file.display()))?;
            positions::range(text, span.start, span.end)
        } else {
            positions::range("", 0, 0)
        };
        items.entry(file).or_default().push(json!({
            "range":range, "severity":if d.severity=="error" {1} else {2},
            "source":"mlc","message":d.message
        }));
    }
    Ok(items)
}

struct Job {
    standalone_library: bool,
    documents: HashMap<String, PathBuf>,
    manifest: Option<(PathBuf, Stamp)>,
    interval: Duration,
    pending: Option<Instant>,
    completed: Option<Instant>,
    worker: Option<JoinHandle<Result<Items, String>>>,
    items: Items,
}

impl Job {
    fn new(key: &Path) -> Self {
        let manifest = ["Project.toml", "project.toml"]
            .into_iter()
            .map(|name| key.join(name))
            .find(|p| p.is_file());
        Self {
            standalone_library: false,
            documents: HashMap::new(),
            manifest: manifest.map(|path| (path, None)),
            interval: Duration::from_secs(DEFAULT_INTERVAL.into()),
            pending: None,
            completed: None,
            worker: None,
            items: Items::new(),
        }
    }

    fn schedule(&mut self) {
        self.items.clear();
        self.pending = Some(Instant::now() + DEBOUNCE);
    }

    fn due(&self, now: Instant) -> bool {
        match self.pending {
            Some(deadline) => now >= deadline,
            None => {
                !self.interval.is_zero()
                    && self
                        .completed
                        .is_some_and(|t| now.duration_since(t) >= self.interval)
            }
        }
    }

    fn poll(&mut self, key: &Path) -> bool {
        let mut refresh = false;
        if let Some((path, previous)) = &mut self.manifest {
            let current = stamp(path);
            if current != *previous {
                *previous = current;
                // check itself reports malformed manifests with the CLI's diagnostics.
                if let Ok(Some(project)) = ProjectFile::load(key) {
                    self.interval = Duration::from_secs(
                        project
                            .project
                            .check_interval
                            .unwrap_or(DEFAULT_INTERVAL)
                            .into(),
                    );
                }
                self.schedule();
                refresh = true;
            }
        }
        if let Some(worker) = &self.worker {
            if !worker.is_finished() {
                return refresh;
            }
            let result = self
                .worker
                .take()
                .unwrap()
                .join()
                .expect("check worker panicked");
            if self.pending.is_none() {
                self.completed = Some(Instant::now());
                let items = result.unwrap_or_else(|message| {
                    let error = json!({
                        "range":positions::range("",0,0),"severity":1,"source":"mlc","message":message
                    });
                    HashMap::from([(key.to_owned(), vec![error])])
                });
                refresh |= items != self.items;
                self.items = items;
            }
        }
        if self.due(Instant::now()) && !self.documents.is_empty() {
            self.pending = None;
            let key = key.to_owned();
            let standalone_library = self.standalone_library;
            self.worker = Some(std::thread::spawn(move || check(&key, standalone_library)));
        }
        refresh
    }
}

#[derive(Default)]
pub(super) struct Checks(HashMap<PathBuf, Job>);

impl Checks {
    pub fn saved(&mut self, uri: &str, path: &Path, saved: &super::Saved) {
        let Ok(path) = path.canonicalize() else {
            return;
        };
        let key = path
            .parent()
            .unwrap()
            .ancestors()
            .find(|p| p.join("Project.toml").is_file() || p.join("project.toml").is_file())
            .unwrap_or(&path);
        self.close(uri);
        let job = self
            .0
            .entry(key.to_owned())
            .or_insert_with(|| Job::new(key));
        // Project targets define their own kind. An isolated module has no
        // executable contract unless it actually declares a top-level main.
        job.standalone_library = key == path && !saved.as_ref().is_ok_and(|s| s.declares_main);
        job.documents.insert(uri.to_owned(), path);
        job.schedule();
    }
    pub fn close(&mut self, uri: &str) {
        for job in self.0.values_mut() {
            job.documents.remove(uri);
        }
    }
    pub fn changed(&mut self, uri: &str) {
        for job in self.0.values_mut() {
            if job.documents.contains_key(uri) {
                job.schedule();
            }
        }
    }
    pub fn poll(&mut self) -> bool {
        let mut refresh = false;
        self.0.retain(|key, job| {
            if job.documents.is_empty() {
                return job.worker.as_ref().is_some_and(|w| !w.is_finished());
            }
            refresh |= job.poll(key);
            true
        });
        refresh
    }
    pub fn merge(&self, uri: &str, items: &mut Vec<Value>) {
        for (key, job) in &self.0 {
            let Some(path) = job.documents.get(uri) else {
                continue;
            };
            for file in [path, key] {
                for item in job.items.get(file).into_iter().flatten() {
                    if !items.iter().any(|old| {
                        old["range"] == item["range"]
                            && old["message"] == item["message"]
                            && old["severity"] == item["severity"]
                    }) {
                        items.push(item.clone());
                    }
                }
                if path == key {
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interval_starts_at_completion_and_zero_keeps_event_checks() {
        let mut job = Job::new(Path::new("main.mml"));
        let now = Instant::now();
        job.completed = Some(now);
        assert!(!job.due(now + Duration::from_secs(59)));
        assert!(job.due(now + Duration::from_secs(60)));
        job.interval = Duration::ZERO;
        assert!(!job.due(now + Duration::from_secs(600)));
        job.schedule();
        let deadline = job.pending.unwrap();
        assert!(!job.due(deadline - Duration::from_millis(1)));
        assert!(job.due(deadline));
    }

    #[test]
    fn later_save_discards_the_running_result() {
        let key = Path::new("main.mml");
        let mut job = Job::new(key);
        job.worker = Some(std::thread::spawn(|| Err("obsolete diagnostic".into())));
        job.schedule();
        while !job.worker.as_ref().unwrap().is_finished() {
            std::thread::yield_now();
        }
        assert!(!job.poll(key));
        assert!(job.items.is_empty());
        assert!(job.pending.is_some());
    }
}
