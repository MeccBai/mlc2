//! Files enter discovery with canonical paths. Resolve configured roots once per
//! scan, keeping the original output spelling distinct from the comparison key.
use super::{PathResolver, module_path, packages};
use std::path::{Path, PathBuf};

pub(crate) struct DiscoveryPaths<'a> {
    pub(crate) project_root: Option<PathBuf>,
    pub(crate) library_roots: Vec<PathBuf>,
    staging_root: Option<PathBuf>,
    package_roots: Vec<PathBuf>,
    toolchains: Vec<(PathBuf, PathBuf)>,
    target_prefix: PathBuf,
    output: &'a Path,
    library_output: PathBuf,
    library_fallback: PathBuf,
}

impl PathResolver {
    pub(crate) fn discovery_paths(&self) -> DiscoveryPaths<'_> {
        let staging_root = self
            .package_identity
            .as_ref()
            .and_then(|(root, _)| root.canonicalize().ok());
        let package_roots = self
            .packages
            .iter()
            .filter(|package| package.target.is_none())
            .filter_map(|package| package.root.canonicalize().ok())
            .collect();
        let toolchains = self
            .toolchain_packages
            .iter()
            .filter_map(|package| {
                let canonical = package.root.canonicalize().ok()?;
                let output = package
                    .root
                    .join(".compiled/objects")
                    .join(self.std_mode().directory())
                    .join(&self.triplet);
                Some((canonical, output))
            })
            .collect();
        let library_cache = self
            .lib_cache
            .as_ref()
            .map(|dir| dir.parent().unwrap().parent().unwrap().to_owned())
            .unwrap_or_else(|| self.package_root.join("cache/loose"));
        DiscoveryPaths {
            project_root: self.project_root.canonicalize().ok(),
            library_roots: self
                .imports
                .source_roots()
                .into_iter()
                .filter_map(|root| root.canonicalize().ok())
                .collect(),
            staging_root,
            package_roots,
            toolchains,
            target_prefix: Path::new("targets").join(&self.triplet),
            output: &self.output,
            library_output: library_cache
                .join(self.mode.directory())
                .join(&self.triplet),
            library_fallback: self
                .build_root
                .join("objects")
                .join(self.mode.directory())
                .join(&self.triplet)
                .join("lib"),
        }
    }
}

impl DiscoveryPaths<'_> {
    pub(crate) fn package_module_name(&self, file: &Path) -> Option<String> {
        let relative = self
            .staging_root
            .iter()
            .chain(&self.package_roots)
            .chain(self.toolchains.iter().map(|(root, _)| root))
            .find_map(|root| file.strip_prefix(root).ok())?;
        Some(packages::module_path(
            relative
                .strip_prefix(&self.target_prefix)
                .unwrap_or(relative),
        ))
    }

    pub(crate) fn artifact_stems(&self, file: &Path, module: &str) -> Result<Vec<PathBuf>, String> {
        let relative = module_path(module)?;
        if let Some((_, output)) = self
            .toolchains
            .iter()
            .find(|(root, _)| file.starts_with(root))
        {
            return Ok(vec![
                output.join(&relative),
                self.output.join("packages").join(relative),
            ]);
        }
        if self.package_roots.iter().any(|root| file.starts_with(root)) {
            return Ok(vec![self.output.join("packages").join(relative)]);
        }
        if self.library_roots.iter().any(|root| file.starts_with(root)) {
            return Ok(vec![
                self.library_output.join(&relative),
                self.library_fallback.join(relative),
            ]);
        }
        Ok(vec![self.output.join(relative)])
    }
}
