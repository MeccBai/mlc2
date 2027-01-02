//! Target-specific import and artifact layout.
use crate::packages;
use crate::{
    config::GlobalConfig,
    plan::ImportResolver,
    project::{BuildMode, CtfeConfig, ProjectFile, SafeConfig},
};
use mlc_diagnostic as diagnostic;
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
mod discovery;
mod modules;
pub(crate) use discovery::DiscoveryPaths;
#[cfg(test)]
mod tests;

/// Default target follows the platform this compiler executable was built for.
pub const HOST_TRIPLET: &str = mlc_manifest::Target::host().triplet();

#[derive(Debug, Clone)]
pub struct PathResolver {
    pub project_root: PathBuf,
    pub driver: bool,
    /// Host dependencies, including those required by imported source packages.
    pub drivers: BTreeMap<String, PathBuf>,
    pub local_drivers: BTreeMap<String, PathBuf>,
    pub package_root: PathBuf,
    pub requirements: Vec<packages::Requirement>,
    pub packages: Vec<packages::Resolved>,
    pub toolchain_packages: Vec<packages::Resolved>,
    installed_roots: Vec<(PathBuf, String)>,
    pub package_identity: Option<(PathBuf, String)>,
    pub ctfe_max_time: std::time::Duration,
    safe: crate::project::SafeProfiles,
    pub mode: BuildMode,
    pub check_config: crate::project::CheckConfig,
    pub strict: bool,
    pub build_root: PathBuf,
    pub imports: ImportResolver,
    pub triplet: String,
    pub output: PathBuf,
    pub lib_cache: Option<PathBuf>,
    pub lib_fallback: PathBuf,
}

impl PathResolver {
    /// Target name selects a Project.Targets entry; no selection uses Project.Triplet.
    pub fn load(
        executable: &Path,
        project_root: &Path,
        target: Option<&str>,
    ) -> Result<Self, diagnostic::Report> {
        Self::new(
            executable,
            project_root,
            target,
            &GlobalConfig::load_default()?,
        )
    }

    pub fn new(
        executable: &Path,
        project_root: &Path,
        target: Option<&str>,
        global: &GlobalConfig,
    ) -> Result<Self, mlc_diagnostic::Report> {
        let project = ProjectFile::load(project_root)?;
        Self::with_project(executable, project_root, target, global, project).map_err(Into::into)
    }

    /// Resolve a standalone source without reading any project configuration.
    pub fn standalone(
        executable: &Path,
        root: &Path,
        global: &GlobalConfig,
    ) -> Result<Self, String> {
        Self::with_project(executable, root, None, global, None)
    }

    fn with_project(
        executable: &Path,
        project_root: &Path,
        target: Option<&str>,
        global: &GlobalConfig,
        project: Option<ProjectFile>,
    ) -> Result<Self, String> {
        let selected = match (project.as_ref(), target) {
            (Some(project), Some(name)) => Some(
                project
                    .project
                    .targets
                    .iter()
                    .find(|t| t.name == name)
                    .ok_or_else(|| format!("Unknown project target: {name}"))?,
            ),
            (None, Some(_)) => return Err("Named target requires Project.toml".into()),
            _ => None,
        };
        let driver = selected.is_some_and(|t| t.kind == crate::project::TargetKind::Driver);
        let triplet = if driver {
            HOST_TRIPLET
        } else {
            selected
                .and_then(|t| t.triplet.as_deref())
                .or_else(|| project.as_ref().and_then(|p| p.project.triplet.as_deref()))
                .unwrap_or(HOST_TRIPLET)
        };
        validate_triplet(triplet)?;
        let output = project_root.join(
            project
                .as_ref()
                .map(|p| p.project.output_dir.as_path())
                .unwrap_or(Path::new("build")),
        );
        let dirs = selected
            .and_then(|t| t.lib_dirs.as_ref())
            .or_else(|| project.as_ref().and_then(|p| p.project.lib_dirs.as_ref()));
        let lib_dirs = if let Some(dirs) = dirs {
            dirs.iter()
                .map(|dir| project_root.join(dir).join(triplet))
                .collect()
        } else if let Some(dirs) = &global.lib_dirs {
            dirs.iter().map(|dir| dir.join(triplet)).collect()
        } else {
            vec![]
        };
        let cache = selected.and_then(|t| t.lib_cache_dir.as_ref()).or_else(|| {
            project
                .as_ref()
                .and_then(|p| p.project.lib_cache_dir.as_ref())
        });
        let lib_cache = cache
            .map(|dir| project_root.join(dir))
            .or_else(|| global.lib_cache_dir.clone())
            .map(|dir| dir.join("debug").join(triplet));
        let mode = if driver {
            BuildMode::Release
        } else {
            selected
                .and_then(|target| target.profile.or(target.mode))
                .or_else(|| project.as_ref().and_then(|project| project.project.mode))
                .unwrap_or_default()
        };
        let mut paths = Self {
            driver,
            drivers: BTreeMap::new(),
            local_drivers: BTreeMap::new(),
            project_root: project_root.to_owned(),
            package_root: packages::installation(executable),
            requirements: if project.is_none() {
                packages::default_requirements()
            } else {
                selected.map(|t| t.requires.clone()).unwrap_or_default()
            },
            packages: vec![],
            toolchain_packages: vec![],
            installed_roots: vec![],
            package_identity: None,
            ctfe_max_time: project
                .as_ref()
                .map(|p| p.ctfe.max_time)
                .unwrap_or_else(|| CtfeConfig::default().max_time),
            safe: project.as_ref().map(|file| file.safe).unwrap_or_default(),
            mode,
            check_config: selected.map(|target| target.check_config).unwrap_or_default(),
            strict: selected.is_some_and(|target| target.strict),
            build_root: output.clone(),
            imports: ImportResolver { lib_dirs },
            triplet: triplet.into(),
            lib_cache,
            lib_fallback: output.join("objects/lib").join(triplet),
            output: output.join("objects").join(triplet),
        };
        if let (Some(target), Some(project)) = (selected, project.as_ref()) {
            for req in &target.requires {
                if req.kind == packages::PackageType::Driver
                    && req.version == project.project.version
                    && let Some(local) = project.project.targets.iter().find(|t| {
                        t.name == req.name && t.kind == crate::project::TargetKind::Driver
                    })
                {
                    paths
                        .local_drivers
                        .insert(req.name.clone(), local.source_path(project_root));
                }
            }
        }
        paths.configure_output(output, mode);
        Ok(paths)
    }

    pub fn safe(&self) -> SafeConfig {
        if self.driver {
            SafeConfig::default()
        } else {
            self.safe.for_mode(self.mode)
        }
    }

    pub fn std_mode(&self) -> crate::project::BuildMode {
        packages::profile(self.mode)
    }

    pub fn configure_output(&mut self, root: PathBuf, mode: crate::project::BuildMode) {
        self.mode = mode;
        self.build_root = root;
        self.output = self
            .build_root
            .join("objects")
            .join(mode.directory())
            .join(&self.triplet);
        self.lib_fallback = self.output.join("lib");
        if let Some(cache) = self
            .lib_cache
            .as_ref()
            .and_then(|path| path.parent())
            .and_then(|path| path.parent())
        {
            self.lib_cache = Some(cache.join(self.mode.directory()).join(&self.triplet));
        }
    }

    fn toolchain_package(&self, file: &Path) -> Option<&packages::Resolved> {
        self.toolchain_packages.iter().find(|package| {
            package
                .root
                .canonicalize()
                .is_ok_and(|root| file.starts_with(root))
        })
    }

    pub fn source_mode(&self, file: &Path) -> BuildMode {
        if self.toolchain_package(file).is_some() {
            self.std_mode()
        } else {
            self.mode
        }
    }

    pub(crate) fn cached_declaration_roots(&self) -> Vec<PathBuf> {
        self.lib_cache.iter().cloned().collect()
    }
}

pub fn validate_triplet(triplet: &str) -> Result<(), String> {
    if triplet.is_empty()
        || !triplet
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        || triplet == "."
        || triplet == ".."
    {
        return Err(format!("Invalid target triplet: {triplet}"));
    }
    Ok(())
}

fn module_path(module: &str) -> Result<PathBuf, String> {
    let mut path = PathBuf::new();
    for segment in module.split("::") {
        if segment.is_empty()
            || segment.contains(['/', '\\', ':', '.'])
            || !matches!(
                Path::new(segment).components().next(),
                Some(Component::Normal(_))
            )
        {
            return Err(format!("Invalid module name: {module}"));
        }
        path.push(segment);
    }
    Ok(path)
}

impl PathResolver {
    pub fn driver_library(&self, name: &str) -> PathBuf {
        self.build_root
            .join("drivers")
            .join(HOST_TRIPLET)
            .join(format!("{name}.{}", std::env::consts::DLL_EXTENSION))
    }

    pub fn is_driver_import(&self, file: &Path, name: &str) -> bool {
        self.owner(file)
            .map_or(&self.requirements, |p| &p.package.requires)
            .iter()
            .any(|r| r.kind == packages::PackageType::Driver && r.name == name)
    }

    pub fn resolve_packages(&mut self) -> Result<(), String> {
        self.resolve_dependencies(true)
    }

    /// Editor indexing consumes only the provider's published syntax.
    pub fn resolve_index_packages(&mut self) -> Result<(), String> {
        self.resolve_dependencies(false)
    }

    fn resolve_dependencies(&mut self, host_drivers: bool) -> Result<(), String> {
        let registry = crate::packages::Registry::load(&self.package_root)?;
        self.drivers.clear();
        let mut external = Vec::new();
        let mut names = BTreeMap::new();
        for req in &self.requirements {
            if let Some(previous) = names.insert(&req.name, req)
                && previous != req
            {
                return Err(format!("Conflicting requirements for package {}", req.name));
            }
            if !host_drivers && req.kind == packages::PackageType::Driver {
                continue;
            }
            if self.local_drivers.contains_key(&req.name)
                && req.kind == packages::PackageType::Driver
            {
                self.drivers
                    .insert(req.name.clone(), self.driver_library(&req.name));
            } else {
                external.push(req.clone());
            }
        }
        self.installed_roots.clear();
        self.packages.clear();
        self.toolchain_packages.clear();
        for package in registry.resolve(&self.package_root, &external, self.mode, &self.triplet)? {
            if package.requirement.kind == packages::PackageType::Driver {
                if host_drivers {
                    self.drivers
                        .insert(package.requirement.name, package.library.unwrap());
                }
                continue;
            }
            let canonical = package
                .root
                .canonicalize()
                .map_err(|e| format!("{}: {e}", package.root.display()))?;
            self.installed_roots
                .push((canonical, package.requirement.name.clone()));
            if package.requirement.kind == packages::PackageType::Source
                && packages::TOOLCHAIN.contains(&package.requirement.name.as_str())
            {
                self.toolchain_packages.push(package);
            } else {
                self.packages.push(package);
            }
        }
        Ok(())
    }
}
