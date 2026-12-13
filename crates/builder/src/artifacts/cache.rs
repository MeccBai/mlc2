//! Checksummed, atomically replaced local build products.
use super::{content_hash, from_binary, to_binary};
use serde::{Serialize, de::DeserializeOwned};
use std::{fs, io::Write, path::Path};

pub fn read<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let Some((_, data)) = bytes
        .split_at_checked(64)
        .filter(|(hash, data)| content_hash(data).as_bytes() == *hash)
    else {
        return Err(format!(
            "Damaged build cache {}. Run mlc clean.",
            path.display()
        ));
    };
    from_binary(data)
        .map(Some)
        .map_err(|e| format!("{}: {e}", path.display()))
}

pub fn write(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let data = to_binary(value)?;
    let parent = path.parent().unwrap();
    let write = || -> std::io::Result<()> {
        fs::create_dir_all(parent)?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        tmp.write_all(content_hash(&data).as_bytes())?;
        tmp.write_all(&data)?;
        tmp.persist(path)?;
        Ok(())
    };
    write().map_err(|e| format!("{}: {e}", path.display()))
}
