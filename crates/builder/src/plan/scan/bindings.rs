use super::ResolvedModule;
use mlc_syntax::ImportModule;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Mutex,
};

type Directory = HashMap<Vec<String>, Option<PathBuf>>;

/// Within one scan, files in the same canonical directory have the same
/// search order and package owner. A cached edge from the plan takes priority.
#[derive(Default)]
pub(super) struct Bindings(Mutex<HashMap<PathBuf, Directory>>);

impl Bindings {
    pub fn resolve(
        &self,
        file: &Path,
        import: &ImportModule,
        cached: Option<&Option<PathBuf>>,
        lookup: impl FnOnce(Option<&Option<PathBuf>>) -> Result<ResolvedModule, String>,
    ) -> Result<ResolvedModule, String> {
        if cached.is_some() {
            return lookup(cached);
        }
        let parent = file.parent().unwrap();
        let found = self
            .0
            .lock()
            .unwrap()
            .get(parent)
            .and_then(|entries| entries.get(import.path()))
            .cloned();
        if found.is_some() {
            return lookup(found.as_ref());
        }
        // Never hold the directory lock across I/O. Diagnostics refer to the
        // importer, so only successful bindings can be shared.
        let edge = lookup(None)?;
        let winner = match &edge {
            ResolvedModule::File(path, _) => Some(path.clone()),
            ResolvedModule::Builtin(_) => None,
        };
        self.0
            .lock()
            .unwrap()
            .entry(parent.to_owned())
            .or_default()
            .insert(import.path().to_vec(), winner);
        Ok(edge)
    }
}
