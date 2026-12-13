use super::*;
use std::io::Write;

const MAGIC: &[u8; 8] = b"MLCDEPS1";

pub(super) fn read(path: &Path) -> Result<Index, String> {
    let empty = || Index {
        targets: BTreeMap::new(),
    };
    let mut timer = mlc_builder::timing::Timer::new("deps");
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(empty()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    timer.mark("read");
    if !bytes.starts_with(MAGIC) {
        return Err(format!(
            "Invalid dependency index: {}. Run mlc clean --all.",
            path.display()
        ));
    }
    let (header, payload) = bytes
        .split_at_checked(12)
        .ok_or_else(|| format!("Truncated dependency header: {}", path.display()))?;
    if header[8..] != mlc_manifest::BUILD_NUMBER.to_le_bytes() {
        return Ok(empty());
    }
    let index = rmp_serde::from_slice(payload).map_err(|e| format!("{}: {e}", path.display()))?;
    timer.mark("decode");
    Ok(index)
}

impl Dependencies {
    pub(super) fn update(&self, edit: impl FnOnce(&mut Index)) -> Result<(), String> {
        // Parallel targets share one index. Serialize only the read/modify/replace.
        let parent = self.path.parent().unwrap();
        let lock = fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(parent.join(format!("{}.lock", mlc_manifest::DEPS_FILE)))
            .map_err(|e| e.to_string())?;
        lock.lock().map_err(|e| e.to_string())?;
        let mut index = read(&self.path)?;
        edit(&mut index);
        let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
        let payload = rmp_serde::to_vec_named(&index).map_err(|e| e.to_string())?;
        temp.write_all(MAGIC)
            .and_then(|_| temp.write_all(&mlc_manifest::BUILD_NUMBER.to_le_bytes()))
            .and_then(|_| temp.write_all(&payload))
            .map_err(|e| e.to_string())?;
        temp.persist(&self.path).map_err(|e| e.to_string())?;
        Ok(())
    }
}
