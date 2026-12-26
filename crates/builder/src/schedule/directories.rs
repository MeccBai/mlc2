//! Writable directory hints live for one build. An actual publication failure
//! still tries the remaining stems, even for a previously writable directory.
use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

#[derive(Default)]
pub(super) struct Directories {
    checked: Mutex<HashMap<PathBuf, Arc<Mutex<bool>>>>,
}

impl Directories {
    fn prepare(&self, root: &Path) -> io::Result<()> {
        let slot = {
            let mut checked = self.checked.lock().unwrap();
            match checked.get(root) {
                Some(slot) => slot.clone(),
                None => checked.entry(root.to_owned()).or_default().clone(),
            }
        };
        let mut writable = slot.lock().unwrap();
        if !*writable {
            fs::create_dir_all(root)?;
            tempfile::NamedTempFile::new_in(root)?.close()?;
            *writable = true;
        }
        Ok(())
    }

    pub fn select<'a>(&self, stems: &'a [PathBuf]) -> Result<(&'a Path, Vec<String>), String> {
        let mut warnings = Vec::new();
        for stem in stems {
            let root = stem.parent().expect("artifact stem has a parent");
            match self.prepare(root) {
                Ok(()) => return Ok((stem, warnings)),
                Err(error) => warnings.push(format!(
                    "Cache directory {} is not writable: {error}",
                    root.display()
                )),
            }
        }
        Err(warnings.join("\n"))
    }
}
