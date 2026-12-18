//! Separate immutable module artifacts from per-argument results. A cache hit
//! never needs to start a worker or load LLVM.
use super::*;
use mlc_builder::artifacts::{content_hash, semantic_hash};
use std::{fs, io::Write};

#[derive(Serialize, Deserialize)]
struct Record {
    compiler_build: u32,
    temp_ast_hash: String,
    optimization: String,
    library_file: String,
    library_hash: String,
    result_hash: String,
    output_hash: String,
}
pub(super) struct ResultCache {
    dir: PathBuf,
    module: String,
    library: PathBuf,
}
impl ResultCache {
    pub fn new(root: &Path, call: &str, module: &str, library: &Path) -> Self {
        Self {
            dir: root.join(call),
            module: module.into(),
            library: library.to_owned(),
        }
    }
    pub fn load(&self) -> Option<(Vec<u8>, Vec<u8>)> {
        let record: Record =
            toml::from_str(&fs::read_to_string(self.dir.join("cache.toml")).ok()?).ok()?;
        if record.compiler_build != mlc_manifest::BUILD_NUMBER
            || record.temp_ast_hash != self.module
            || record.optimization != "O3"
            || self.dir.parent()?.join(&record.library_file) != self.library
        {
            return None;
        }
        let result = fs::read(self.dir.join("result.bin")).ok()?;
        let output = fs::read(self.dir.join("worker.log")).ok()?;
        if content_hash(&result) != record.result_hash
            || content_hash(&output) != record.output_hash
            || content_hash(&fs::read(&self.library).ok()?) != record.library_hash
        {
            return None;
        }
        Some((result, output))
    }
    pub fn publish(&self, result: &[u8], output: &[u8]) -> Result<(), String> {
        let record = Record {
            compiler_build: mlc_manifest::BUILD_NUMBER,
            temp_ast_hash: self.module.clone(),
            optimization: "O3".into(),
            library_file: self
                .library
                .strip_prefix(self.dir.parent().unwrap())
                .unwrap_or(&self.library)
                .to_string_lossy()
                .into_owned(),
            library_hash: content_hash(&read(&self.library)?),
            result_hash: content_hash(result),
            output_hash: content_hash(output),
        };
        atomic(&self.dir.join("result.bin"), result)?;
        atomic(&self.dir.join("worker.log"), output)?;
        atomic(
            &self.dir.join("cache.toml"),
            toml::to_string(&record)
                .map_err(|e| e.to_string())?
                .as_bytes(),
        )
    }
}
pub(super) fn read(path: &Path) -> Result<Vec<u8>, String> {
    fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}
pub(super) fn atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path.parent().unwrap();
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    file.write_all(bytes).map_err(|e| e.to_string())?;
    match file.persist(path) {
        Ok(_) => Ok(()),
        Err(_) if fs::read(path).is_ok_and(|x| x == bytes) => Ok(()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}
impl Executor {
    pub(super) fn fingerprint(&self, owner: usize) -> Result<String, String> {
        self.fingerprints[owner]
            .get_or_init(|| {
                let compiler = self
                    .compiler_hash
                    .get_or_init(|| {
                        std::env::current_exe()
                            .map_err(|e| e.to_string())
                            .and_then(|file| read(&file).map(|b| content_hash(&b)))
                    })
                    .as_ref()
                    .map_err(Clone::clone)?;
                let modules = self
                    .order(owner)
                    .iter()
                    .map(|id| {
                        let t = &self.plan.targets[id.0];
                        let host = match &t.input {
                            TargetInput::Declaration(a) => a.manifest.config.ctfe_hash.as_deref(),
                            _ => None,
                        };
                        (&t.module_name, (&self.modules[&id.0], &t.usings, host))
                    })
                    .collect::<BTreeMap<_, _>>();
                semantic_hash(&(
                    compiler,
                    self.driver.as_ref().filter(|_| owner==self.plan.entry.0),
                    HOST_ABI,
                    mlc_manifest::BUILD_NUMBER,
                    HOST,
                    &self.plan.targets[owner].module_name,
                    modules,
                ))
            })
            .clone()
    }
}
