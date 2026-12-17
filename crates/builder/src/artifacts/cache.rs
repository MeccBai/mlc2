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
    Ok(decode(&bytes))
}

pub fn verified_payload(bytes: &[u8]) -> Option<&[u8]> {
    bytes
        .split_at_checked(64)
        .filter(|(hash, data)| content_hash(data).as_bytes() == *hash)
        .map(|(_, data)| data)
}

pub fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Option<T> {
    from_binary(verified_payload(bytes)?).ok()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_cache_entries_can_be_replaced() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("cached");
        assert_eq!(read::<u32>(&path).unwrap(), None);
        fs::write(&path, b"damaged").unwrap();
        assert_eq!(read::<u32>(&path).unwrap(), None);
        write(&path, &vec!["incompatible"]).unwrap();
        assert_eq!(read::<u32>(&path).unwrap(), None);
        write(&path, &42u32).unwrap();
        assert_eq!(read::<u32>(&path).unwrap(), Some(42));
    }
}
