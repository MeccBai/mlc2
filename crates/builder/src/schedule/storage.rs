//! Cache placement and publication fallback, independent of compilation.
use crate::artifacts::{self, Artifact, ArtifactPaths, GenericBundle, Manifest};
use std::path::{Path, PathBuf};

pub(super) fn publish(
    stems: &[PathBuf],
    chosen: &Path,
    mut manifest: Manifest,
    templates: Option<GenericBundle>,
    object: Option<&[u8]>,
    ctfe: Option<&[u8]>,
    target: &str,
    source: &str,
) -> Result<Artifact, String> {
    let mut warnings = vec![];
    for stem in stems.iter().skip_while(|stem| stem.as_path() != chosen) {
        let paths = ArtifactPaths::new(stem, target);
        if let Some(bytes) = ctfe
            && let Err(error) = artifacts::publish_ctfe(&paths.manifest, bytes)
        {
            warnings.push(error);
            continue;
        }
        match paths.commit_cache(&mut manifest, templates.as_ref(), object) {
            Ok(()) => {
                return Ok(Artifact {
                    shared: false,
                    warnings,
                    path: paths.manifest,
                    object: object.map(|_| paths.object),
                    object_hash: manifest.config.object_hash.clone(),
                    manifest,
                    templates,
                    source_text: Some(source.into()),
                });
            }
            Err(error) => warnings.push(format!(
                "Cache publication failed at {}: {error}",
                stem.display()
            )),
        }
    }
    Err(warnings.join("\n"))
}

#[cfg(test)]
#[test]
fn cached_publication_uses_source_snapshot_and_validates_on_reload() {
    use std::fs;
    let root = tempfile::tempdir().unwrap();
    let source_file = root.path().join("test.mml");
    let source = "export func<T> id(x:T) -> T { return x; }";
    let tokens = mlc_syntax::lexer::tokenize(source).unwrap();
    let (module, errors) = mlc_syntax::parser::parse(&tokens.tokens, source.len());
    assert!(errors.is_empty());
    let (mut manifest, templates) = Manifest::source_artifacts(
        &module.unwrap(),
        &Default::default(),
        Default::default(),
        None,
        source_file.to_str().unwrap().into(),
        "test".into(),
    )
    .unwrap();
    manifest.config.file_hash = artifacts::content_hash(source.as_bytes());
    assert!(templates.is_some());

    // Force a late publication failure after writing the primary object.
    let stems = [root.path().join("test"), root.path().join("fallback/test")];
    let primary = ArtifactPaths::new(&stems[0], "windows");
    fs::create_dir(&primary.generic).unwrap();
    let built = publish(
        &stems,
        &stems[0],
        manifest,
        templates,
        Some(b"compiled object"),
        None,
        "windows",
        source,
    )
    .unwrap();
    assert_eq!(built.warnings.len(), 1);
    assert!(!primary.manifest.exists());
    assert_eq!(built.source_text.as_deref(), Some(source));
    assert!(
        artifacts::load(&built.path)
            .unwrap_err()
            .contains("Source unavailable")
    );

    fs::write(&source_file, source).unwrap();
    let loaded = artifacts::load(&built.path).unwrap();
    assert_eq!(built.manifest, loaded.manifest);
    assert_eq!(built.templates, loaded.templates);
    assert_eq!(built.object, loaded.object);
    assert_eq!(built.object_hash, loaded.object_hash);
    fs::write(built.object.unwrap(), b"corrupt").unwrap();
    assert!(
        artifacts::load(&built.path)
            .unwrap_err()
            .contains("Artifact hash mismatch")
    );
}
