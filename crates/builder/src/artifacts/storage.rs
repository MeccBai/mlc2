use super::*;
use mlc_syntax::serialization::from_toml;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone)]
pub struct ArtifactPaths {
    pub manifest: PathBuf,
    pub object: PathBuf,
    pub generic: PathBuf,
}
impl ArtifactPaths {
    pub fn new(stem: &Path, target: &str) -> Self {
        Self {
            manifest: stem.with_extension(mlc_manifest::SYMBOL_EXTENSION),
            object: stem.with_extension(mlc_manifest::object_extension(target)),
            generic: stem.with_extension(mlc_manifest::GENERIC_EXTENSION),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Artifact {
    /// Resolved linkage at this import site, independent of persisted declarations.
    pub shared: bool,
    pub warnings: Vec<String>,
    pub path: PathBuf,
    pub manifest: Manifest,
    pub templates: Option<GenericBundle>,
    pub object: Option<PathBuf>,
    pub object_hash: Option<String>,
    pub source_text: Option<std::sync::Arc<str>>,
}

pub fn load(path: &Path) -> Result<Artifact, String> {
    let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let manifest: Manifest = from_binary(&bytes)?;
    if manifest.config.format_version != FORMAT_VERSION {
        return Err("Unsupported artifact format version".into());
    }
    if manifest.config.object == ObjectMode::Source
        && manifest.computed_symbols_hash()? != manifest.config.symbols_hash
    {
        return Err("Declaration hash mismatch".into());
    }
    let source_text = if manifest.config.object == ObjectMode::Source {
        let source = fs::read(&manifest.config.source_file)
            .map_err(|e| format!("Source unavailable: {e}"))?;
        if content_hash(&source) != manifest.config.file_hash {
            return Err("Source hash mismatch".into());
        }
        Some(
            String::from_utf8(source)
                .map_err(|e| format!("Invalid source: {e}"))?
                .into(),
        )
    } else {
        None
    };
    let root = path.parent().ok_or("Manifest has no parent")?;
    if manifest.config.global_init.is_some() && manifest.config.object_file.is_none() {
        return Err("Global initialization entry requires an object artifact".into());
    }
    if manifest.config.object == ObjectMode::Source
        && (manifest.config.object_file.is_some() != manifest.config.object_hash.is_some()
            || manifest.config.generic.is_some() != manifest.config.generic_file_hash.is_some())
    {
        return Err("Incomplete artifact hash metadata".into());
    }
    if manifest.config.object == ObjectMode::None
        && (manifest.config.object_file.is_some() || manifest.config.generic.is_some())
    {
        return Err("Declaration-only artifacts cannot contain objects or templates".into());
    }
    let (object, object_hash) = match &manifest.config.object_file {
        Some(name) => {
            let file = referenced_file(root, name)?;
            let contents = fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
            let hash = content_hash(&contents);
            if manifest.config.object == ObjectMode::Source
                && manifest.config.object_hash.as_deref() != Some(hash.as_str())
            {
                return Err(format!("Artifact hash mismatch: {}", file.display()));
            }
            (Some(file), Some(hash))
        }
        None => (None, None),
    };
    let templates = match &manifest.config.generic {
        Some(name) => {
            let hash = manifest.config.generic_file_hash.as_deref()
                .ok_or("Missing generic file hash")?;
            let bytes = checked_file(root, name, hash)?;
            let bundle: GenericBundle = from_binary(&bytes)?;
            if bundle.format_version != FORMAT_VERSION
                || bundle.module_name != manifest.config.module_name
                || (manifest.config.object == ObjectMode::Source
                    && bundle.source_file != manifest.config.source_file)
                || super::template_hash(&bundle.restore(&manifest.symbols)?, &manifest.symbols.summary.using_table)?
                    != manifest.config.generic_hash
            {
                return Err("Generic metadata/hash mismatch".into());
            }
            Some(bundle)
        }
        None if manifest.config.object == ObjectMode::None
            || manifest.config.generic_hash.is_empty() =>
        {
            None
        }
        _ => return Err("Incomplete generic metadata".into()),
    };
    Ok(Artifact {
        shared: false,
        warnings: vec![],
        path: path.to_owned(),
        manifest,
        templates,
        object,
        object_hash,
        source_text,
    })
}

fn checked_file(root: &Path, name: &str, expected: &str) -> Result<Vec<u8>, String> {
    let path = referenced_file(root, name)?;
    let bytes = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    if content_hash(&bytes) != expected {
        return Err(format!("Artifact hash mismatch: {}", path.display()));
    }
    Ok(bytes)
}

fn referenced_file(root: &Path, name: &str) -> Result<PathBuf, String> {
    // Produced references are sibling filenames, never absolute or traversal paths.
    let path = Path::new(name);
    if path.components().count() != 1
        || !matches!(
            path.components().next(),
            Some(std::path::Component::Normal(_))
        )
    {
        return Err("Artifact reference must be a sibling filename".into());
    }
    let path = root.join(path);
    if !path.is_file() {
        return Err(format!("Artifact file not found: {}", path.display()));
    }
    Ok(path)
}

// Recover the host reference even if the old target object cannot be loaded.
fn retained_host(paths: &ArtifactPaths, next: &Metadata) -> Option<String> {
    let old: Manifest = from_binary(&fs::read(&paths.manifest).ok()?).ok()?;
    let prev = old.config;
    if prev.format_version != FORMAT_VERSION
        || prev.object != ObjectMode::Source
        || prev.source_file != next.source_file
        || prev.module_name != next.module_name
        || prev.file_hash != next.file_hash
        || prev.dependencies != next.dependencies
    {
        return None;
    }
    let hash = prev.ctfe_hash?;
    let bytes = fs::read(paths.manifest.with_extension(mlc_manifest::CTFE_EXTENSION)).ok()?;
    (content_hash(&bytes) == hash).then_some(hash)
}

/// Publish data first, manifest last. A failed publication never looks like a valid cache hit.
pub fn publish(
    paths: &ArtifactPaths,
    mut manifest: Manifest,
    templates: Option<GenericBundle>,
    object: Option<&[u8]>,
) -> Result<Artifact, String> {
    if manifest.config.object == ObjectMode::None && (object.is_some() || templates.is_some()) {
        return Err("Declaration-only publication cannot contain objects or templates".into());
    }
    paths.commit(&mut manifest, templates.as_ref(), object, write_atomic)?;
    load(&paths.manifest)
}

impl ArtifactPaths {
    /// The worker owns the exact source snapshot and payloads being published.
    /// Only a later, independent cache lookup needs to load and verify them.
    pub(crate) fn commit_cache(
        &self,
        manifest: &mut Manifest,
        templates: Option<&GenericBundle>,
        object: Option<&[u8]>,
    ) -> Result<(), String> {
        let has_host = manifest.config.ctfe_hash.is_some();
        let result = self.commit(manifest, templates, object, |path, bytes| {
            replace(path, bytes, Durability::Cache)
        });
        // A fallback directory must retain its own host sidecar, never the
        // digest recovered from a failed publication in another directory.
        if result.is_err() && !has_host {
            manifest.config.ctfe_hash = None;
        }
        result
    }

    fn commit(
        &self,
        manifest: &mut Manifest,
        templates: Option<&GenericBundle>,
        object: Option<&[u8]>,
        write: impl Fn(&Path, &[u8]) -> Result<(), String>,
    ) -> Result<(), String> {
        if manifest.config.object == ObjectMode::Source && manifest.config.ctfe_hash.is_none() {
            manifest.config.ctfe_hash = retained_host(self, &manifest.config);
        }
        if let Some(bytes) = object {
            write(&self.object, bytes)?;
            manifest.config.object_file = Some(filename(&self.object)?);
            manifest.config.object_hash = Some(content_hash(bytes));
        }
        if let Some(bundle) = templates {
            let bytes = to_binary(bundle)?;
            write(&self.generic, &bytes)?;
            manifest.config.generic = Some(filename(&self.generic)?);
            manifest.config.generic_file_hash = Some(content_hash(&bytes));
        }
        write(&self.manifest, &to_binary(manifest)?)
    }
}

/// Compile a restricted C header into a target-specific declaration-only artifact.
pub fn convert_c_header(
    input: &Path,
    output: &Path,
    module: &str,
    target: &str,
) -> Result<(), mlc_diagnostic::Report> {
    if output
        .extension()
        .is_none_or(|extension| extension != mlc_manifest::SYMBOL_EXTENSION)
    {
        return Err(format!(
            "Symbol output must use the .{} extension",
            mlc_manifest::SYMBOL_EXTENSION
        )
        .into());
    }
    if module.split("::").any(|part| {
        part.is_empty()
            || !part
                .bytes()
                .enumerate()
                .all(|(i, c)| c.is_ascii_alphabetic() || c == b'_' || i > 0 && c.is_ascii_digit())
    }) {
        return Err("Invalid C declaration module name".into());
    }
    for part in module.split("::") {
        let lexed = mlc_syntax::lexer::tokenize(part).map_err(|_| "Invalid C module name")?;
        if !matches!(
            lexed.tokens.as_slice(),
            [(mlc_syntax::lexer::TokenPack::Ident(_), _)]
        ) {
            return Err("C module name is a language keyword; choose another --module name".into());
        }
    }
    let text = fs::read_to_string(input).map_err(|e| format!("{}: {e}", input.display()))?;
    let declarations = ffi_parser::parse(&text, target).map_err(|issue| {
        mlc_diagnostic::Report::new(vec![
            mlc_diagnostic::Diagnostic::error(issue.message).at(
                input.to_string_lossy(),
                std::sync::Arc::<str>::from(text.as_str()),
                issue.span,
            ),
        ])
    })?;
    let mut manifest = Manifest {
        config: Metadata {
            format_version: FORMAT_VERSION,
            module_name: module.into(),
            target: if target == "universal" {
                String::new()
            } else {
                target.into()
            },
            object: ObjectMode::None,
            ..Metadata::default()
        },
        symbols: Symbols::from_module(&declarations),
        requires: vec![],
    };
    manifest.config.symbols_hash = manifest.computed_symbols_hash()?;
    write_atomic(output, &to_binary(&manifest)?).map_err(Into::into)
}

/// Compile a hand-written, declaration-only TOML into a binary symbol artifact.
pub fn convert_toml(input: &Path, output: &Path) -> Result<(), mlc_diagnostic::Report> {
    if output
        .extension()
        .is_none_or(|extension| extension != mlc_manifest::SYMBOL_EXTENSION)
    {
        return Err(format!(
            "Symbol output must use the .{} extension",
            mlc_manifest::SYMBOL_EXTENSION
        )
        .into());
    }
    let text = fs::read_to_string(input).map_err(|e| format!("{}: {e}", input.display()))?;
    toml::from_str::<toml::Value>(&text).map_err(|e| {
        mlc_diagnostic::Report::new(vec![
            mlc_diagnostic::Diagnostic::error(e.message()).at(
                input.to_string_lossy(),
                std::sync::Arc::<str>::from(text.as_str()),
                e.span().unwrap_or(0..0),
            ),
        ])
    })?;
    let mut manifest: Manifest = from_toml(&text)?;
    if !matches!(manifest.config.format_version, 2 | FORMAT_VERSION) {
        return Err("Unsupported artifact format version".into());
    }
    if manifest.config.object != ObjectMode::None
        || manifest.config.object_file.is_some()
        || manifest.config.generic.is_some()
        || manifest.config.global_init.is_some()
    {
        return Err("TOML conversion requires a declaration-only Object = None manifest".into());
    }
    // Declaration-only inputs describe imports, including legacy c_abi prototypes.
    for function in &mut manifest.symbols.functions {
        function.attributes.retain(|a| a != "c_abi" && a != "ffi");
        function.attributes.push("ffi".into());
    }
    manifest.config.format_version = FORMAT_VERSION;
    manifest.config.symbols_hash = manifest.computed_symbols_hash()?;
    write_atomic(output, &to_binary(&manifest)?).map_err(Into::into)
}

fn filename(path: &Path) -> Result<String, String> {
    path.file_name()
        .and_then(|v| v.to_str())
        .map(str::to_owned)
        .ok_or("Non-UTF8 artifact filename".into())
}
/// Publish before the manifest so the metadata never advertises a missing host payload.
pub(crate) fn publish_ctfe(manifest: &Path, bytes: &[u8]) -> Result<(), String> {
    let path = manifest.with_extension(mlc_manifest::CTFE_EXTENSION);
    if fs::read(&path).is_ok_and(|old| old == bytes) {
        return Ok(());
    }
    write_atomic(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}

/// A host-only change must not republish the target object or templates.
pub(crate) fn refresh_ctfe(artifact: &mut Artifact, bytes: &[u8]) -> Result<(), String> {
    publish_ctfe(&artifact.path, bytes)?;
    let digest = content_hash(bytes);
    if artifact.manifest.config.ctfe_hash.as_ref() != Some(&digest) {
        artifact.manifest.config.ctfe_hash = Some(digest);
        write_atomic(&artifact.path, &to_binary(&artifact.manifest)?)?;
    }
    Ok(())
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    replace(path, bytes, Durability::Persistent)
}

pub(crate) fn write_cache(path: &Path, bytes: &[u8]) -> Result<(), String> {
    replace(path, bytes, Durability::Cache)
}

enum Durability {
    Persistent,
    Cache,
}

fn replace(path: &Path, bytes: &[u8], durability: Durability) -> Result<(), String> {
    let root = path.parent().ok_or("Artifact has no parent")?;
    let mut file = tempfile::NamedTempFile::new_in(root)
        .or_else(|error| {
            if error.kind() != std::io::ErrorKind::NotFound {
                return Err(error);
            }
            fs::create_dir_all(root)?;
            tempfile::NamedTempFile::new_in(root)
        })
        .map_err(|error| error.to_string())?;
    file.write_all(bytes).map_err(|e| e.to_string())?;
    if matches!(durability, Durability::Persistent) {
        file.as_file().sync_all().map_err(|e| e.to_string())?;
    }
    file.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}
