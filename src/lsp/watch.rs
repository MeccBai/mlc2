//! Poll dependency stamps off the protocol thread. Registration identity
//! prevents a late event from evicting a newer snapshot for the same URI.
use super::{Stamp, stamp};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

type Files = HashMap<PathBuf, Stamp>;
type Registration = Arc<Files>;
type Registry = Arc<Mutex<HashMap<String, Registration>>>;

pub(super) struct Watches {
    entries: Registry,
    events: mpsc::Receiver<(String, Registration)>,
}

impl Watches {
    pub fn new() -> Self {
        let entries: Registry = Arc::default();
        let registry = Arc::downgrade(&entries);
        let (tx, events) = mpsc::channel();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_millis(200));
                let Some(entries) = registry.upgrade() else {
                    break;
                };
                let batch = entries.lock().unwrap().clone();
                let mut stamps = HashMap::new();
                for (uri, files) in &batch {
                    if files
                        .iter()
                        .any(|(p, old)| *stamps.entry(p).or_insert_with(|| stamp(p)) != *old)
                        && tx.send((uri.clone(), files.clone())).is_err()
                    {
                        return;
                    }
                }
            }
        });
        Self { entries, events }
    }

    pub fn insert(&self, uri: String, files: Files) {
        self.entries.lock().unwrap().insert(uri, Arc::new(files));
    }
    pub fn remove(&self, uri: &str) {
        self.entries.lock().unwrap().remove(uri);
    }
    pub fn is_empty(&self) -> bool {
        self.entries.lock().unwrap().is_empty()
    }
    pub fn depends(&self, uri: &str, path: &Path) -> bool {
        self.entries
            .lock()
            .unwrap()
            .get(uri)
            .is_some_and(|f| f.contains_key(path))
    }
    pub fn changes(&self) -> Vec<String> {
        let mut entries = self.entries.lock().unwrap();
        self.events
            .try_iter()
            .filter_map(|(uri, old)| {
                if !entries
                    .get(&uri)
                    .is_some_and(|current| Arc::ptr_eq(current, &old))
                {
                    return None;
                }
                entries.remove(&uri);
                Some(uri)
            })
            .collect()
    }

    // Disk-only queries have no didSave notifications. Keep their immediate
    // read-after-write semantics without scanning unrelated open documents.
    pub fn disk_changed(&self, uri: &str) -> bool {
        let files = self.entries.lock().unwrap().get(uri).cloned();
        files.is_some_and(|files| files.iter().any(|(p, old)| stamp(p) != *old))
    }
}
