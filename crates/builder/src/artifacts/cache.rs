//! Checksummed, atomically replaced local build products.
use super::{binary::encode_into, content_hash, from_binary};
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
    fs::create_dir_all(path.parent().unwrap()).map_err(|e| format!("{}: {e}", path.display()))?;
    write_in_existing_dir(path, value)
}

/// The batch owner creates the directory once. Keep each entry independently
/// replaceable so readers never observe a checksum without its payload.
pub(crate) fn write_in_existing_dir(path: &Path, value: &impl Serialize) -> Result<(), String> {
    encode(value)?.publish(path)
}

pub(crate) struct Encoded(Vec<u8>);

pub(crate) fn encode(value: &impl Serialize) -> Result<Encoded, String> {
    let data = encode_into(vec![0; 64], value)?;
    Ok(Encoded(data))
}

impl Encoded {
    pub(crate) fn publish(mut self, path: &Path) -> Result<(), String> {
        let data = &mut self.0;
        let (header, payload) = data.split_at_mut(64);
        header.copy_from_slice(content_hash(payload).as_bytes());
        let parent = path.parent().unwrap();
        let write = || -> std::io::Result<()> {
            let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
            tmp.write_all(data)?;
            tmp.persist(path)?;
            Ok(())
        };
        write().map_err(|e| format!("{}: {e}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_write_requires_prepared_directory_and_preserves_cache_format() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("syntax").join("entry");
        let value = vec![7u32; 16_384];
        let error = write_in_existing_dir(&path, &value).unwrap_err();
        assert!(error.contains(&path.display().to_string()));
        assert!(!path.parent().unwrap().exists());

        write(&path, &42u32).unwrap();
        write_in_existing_dir(&path, &value).unwrap();
        assert_eq!(read::<Vec<u32>>(&path).unwrap(), Some(value));
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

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
