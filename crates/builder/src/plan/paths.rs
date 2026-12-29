//! Module search policy shared by discovery and incremental validation.
use crate::paths::PathResolver;
use mlc_manifest::{SOURCE_EXTENSION, SYMBOL_EXTENSION};
use mlc_semantic::ast::builtins::BuiltinModule;
use mlc_syntax::ImportModule;
use std::path::{Component, Path, PathBuf};
pub(super) enum ImportSearch {
    Found(PathBuf),
    Missing(Vec<PathBuf>),
}

impl ImportSearch {
    pub(super) fn require(self, importer: &Path, import: &ImportModule) -> Result<PathBuf, String> {
        match self {
            Self::Found(path) => Ok(path),
            Self::Missing(expected) => Err(format!(
                "{}: import {} not found\nExpected paths:\n{}",
                importer.display(),
                import.path().join("::"),
                expected
                    .iter()
                    .map(|path| format!(
                        "  {}",
                        std::path::absolute(path)
                            .unwrap_or_else(|_| path.clone())
                            .display()
                    ))
                    .collect::<Vec<_>>()
                    .join("\n"),
            )),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ImportResolver {
    pub lib_dirs: Vec<PathBuf>,
}
impl ImportResolver {
    /// Explicit source roots only; installed packages are resolved by PathResolver.
    pub fn source_roots(&self) -> Vec<PathBuf> {
        let mut roots = self.lib_dirs.clone();
        roots.extend(self.common_roots());
        roots
    }
    pub(super) fn common_roots(&self) -> Vec<PathBuf> {
        let bases = self.lib_dirs.iter().filter_map(|path| path.parent());
        bases
            .clone()
            .map(|base| base.join(mlc_manifest::UNIVERSAL_LIB_DIR))
            .chain(bases.map(Path::to_owned))
            .collect()
    }
    pub fn from_executable(_executable: &Path) -> Result<Self, String> {
        Ok(Self { lib_dirs: vec![] })
    }
    pub fn resolve(&self, importer: &Path, import: &ImportModule) -> Result<PathBuf, String> {
        let local = importer.parent().ok_or("Importing file has no directory")?;
        let path = self
            .resolve_in_roots(
                import,
                std::iter::once(local).chain(self.lib_dirs.iter().map(PathBuf::as_path)),
                &[],
            )?
            .require(importer, import)?;
        if path.extension().is_some_and(|ext| ext == SYMBOL_EXTENSION) {
            crate::artifacts::load(&path)?;
        }
        Ok(path)
    }
    pub(super) fn resolve_in_roots<'a>(
        &self,
        import: &ImportModule,
        roots: impl IntoIterator<Item = &'a Path>,
        extra_objects: &'a [PathBuf],
    ) -> Result<ImportSearch, String> {
        if import.path().is_empty() {
            return Err("Empty import path".into());
        }
        let mut relative = PathBuf::new();
        for segment in import.path() {
            let path = Path::new(segment);
            if segment.is_empty()
                || path.components().count() != 1
                || !matches!(path.components().next(), Some(Component::Normal(_)))
                || segment.contains(['/', '\\', ':', '.'])
            {
                return Err(format!("Invalid import segment: {segment}"));
            }
            relative.push(segment);
        }
        let source_ext = SOURCE_EXTENSION;
        let mut candidates = Vec::new();
        for root in roots {
            for extension in [source_ext, SYMBOL_EXTENSION] {
                let candidate = root.join(&relative).with_extension(extension);
                if !candidates.contains(&candidate) {
                    candidates.push(candidate);
                }
            }
        }
        for root in extra_objects {
            let candidate = root
                .join(&relative)
                .with_extension(mlc_manifest::SYMBOL_EXTENSION);
            if !candidates.contains(&candidate) {
                candidates.push(candidate);
            }
        }
        for candidate in &candidates {
            if candidate.is_file() {
                // Discovery validates the selected declaration when visiting it.
                // Rechecking a cached edge only needs the winning path.
                return candidate
                    .canonicalize()
                    .map(ImportSearch::Found)
                    .map_err(|e| e.to_string());
            }
        }
        Ok(ImportSearch::Missing(candidates))
    }
}

pub(super) enum ResolvedModule {
    File(PathBuf, Option<BuiltinModule>),
    Builtin(BuiltinModule),
}

impl ImportResolver {
    pub(super) fn module(
        &self,
        paths: Option<&PathResolver>,
        project: &Path,
        file: &Path,
        import: &ImportModule,
        cached: Option<&Option<PathBuf>>,
    ) -> Result<ResolvedModule, String> {
        let builtin = BuiltinModule::for_import(import.path());
        let selected = match cached {
            Some(path) => path.clone(),
            None => resolve_dependency(paths, self, project, file, import, builtin)?,
        };
        Ok(match selected {
            Some(path) => ResolvedModule::File(path, builtin),
            None => ResolvedModule::Builtin(builtin.expect("validated builtin binding")),
        })
    }
}

#[derive(Default)]
struct ImportRoots {
    targeted: Vec<PathBuf>,
    common: Vec<PathBuf>,
    declarations: Vec<PathBuf>,
}

impl ImportRoots {
    fn new(
        paths: Option<&PathResolver>,
        resolver: &ImportResolver,
        project: &Path,
        file: &Path,
        import: &ImportModule,
    ) -> Self {
        // An installed package resolves its own imports against its dependencies only.
        if paths.is_some_and(|p| p.owner(file).is_some()) {
            return Self::default();
        }
        let own_package = paths
            .and_then(|p| p.package_identity.as_ref())
            .is_some_and(|(_, name)| import.path().first() == Some(name));
        let mut targeted = Vec::new();
        if !own_package {
            targeted.extend(paths.map(|p| p.project_root.clone()));
            targeted.push(project.to_owned());
            if file.starts_with(project) || paths.is_some_and(|p| file.starts_with(&p.project_root))
            {
                targeted.extend(file.parent().map(Path::to_owned));
            }
        }
        targeted.extend(resolver.lib_dirs.iter().cloned());
        Self {
            targeted,
            common: paths.map_or_else(Vec::new, |_| resolver.common_roots()),
            declarations: paths.map_or_else(Vec::new, PathResolver::cached_declaration_roots),
        }
    }
}

pub fn import_candidate_directories(
    paths: &PathResolver,
    project: &Path,
    file: &Path,
    import: &ImportModule,
) -> std::collections::BTreeSet<PathBuf> {
    let roots = ImportRoots::new(Some(paths), &paths.imports, project, file, import);
    let Some((_, segments)) = import.path().split_last() else {
        return Default::default();
    };
    let parent = segments.iter().collect::<PathBuf>();
    roots
        .targeted
        .into_iter()
        .chain(roots.common)
        .chain(roots.declarations)
        .chain(paths.package_import_roots(import))
        .map(|root| root.join(&parent))
        .collect()
}

pub fn resolve_import(
    paths: &PathResolver,
    project: &Path,
    file: &Path,
    import: &ImportModule,
) -> Result<Option<PathBuf>, String> {
    Ok(
        match paths
            .imports
            .module(Some(paths), project, file, import, None)?
        {
            ResolvedModule::File(path, _) => Some(path),
            ResolvedModule::Builtin(_) => None,
        },
    )
}

fn resolve_dependency(
    paths: Option<&PathResolver>,
    resolver: &ImportResolver,
    project: &Path,
    file: &Path,
    import: &ImportModule,
    builtin: Option<BuiltinModule>,
) -> Result<Option<PathBuf>, String> {
    let roots = ImportRoots::new(paths, resolver, project, file, import);
    // While building a package, its own target overrides belong to the project tier.
    if let Some(paths) = paths
        && let Some((_, name)) = &paths.package_identity
        && import.path().first() == Some(name)
    {
        if let Some(path) = paths.package_import(file, import)? {
            return Ok(Some(path));
        }
    }
    let mut expected = Vec::new();
    for (targeted, sources) in [(true, &roots.targeted), (false, &roots.common)] {
        match resolver.resolve_in_roots(import, sources.iter().map(PathBuf::as_path), &[])? {
            ImportSearch::Found(path) => return Ok(Some(path)),
            ImportSearch::Missing(paths) => expected.extend(paths),
        }
        if let Some(paths) = paths
            && let Some(path) = paths.package_import_at(file, import, targeted)?
        {
            return Ok(Some(path));
        }
        if targeted && !roots.declarations.is_empty() {
            match resolver.resolve_in_roots(import, [], &roots.declarations)? {
                ImportSearch::Found(path) => return Ok(Some(path)),
                ImportSearch::Missing(paths) => expected.extend(paths),
            }
        }
    }
    if builtin.is_some() {
        return Ok(None);
    }
    ImportSearch::Missing(expected)
        .require(file, import)
        .map(Some)
}
