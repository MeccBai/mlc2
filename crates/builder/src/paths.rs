//! Target-specific import and artifact layout.
use crate::packages;
use crate::{
    config::GlobalConfig,
    plan::ImportResolver,
    project::{BuildMode, CtfeConfig, ProjectFile, SafeConfig, StdType},
};
use mlc_diagnostic as diagnostic;
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
#[cfg(test)]
mod tests;

/// Default target follows the platform this compiler executable was built for.
pub const HOST_TRIPLET: &str = mlc_manifest::Target::host().triplet();

#[derive(Debug, Clone)]
pub struct PathResolver {
    pub project_root: PathBuf,
    pub driver: bool,
    /// Direct host dependencies only. Never searched as target modules.
    pub drivers: BTreeMap<String, PathBuf>,
    pub local_drivers: BTreeMap<String, PathBuf>,
    pub package_root: PathBuf,
    pub requirements: Vec<packages::Requirement>,
    pub packages: Vec<packages::Resolved>,
    pub toolchain_packages: Vec<packages::Resolved>,
    pub package_identity: Option<(PathBuf, String)>,
    pub ctfe_max_time: std::time::Duration,
    safe: crate::project::SafeProfiles,
    pub mode: BuildMode,
    pub strict: bool,
    pub std_type: Option<StdType>,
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
            requirements: selected.map(|t| t.requires.clone()).unwrap_or_default(),
            packages: vec![],
            toolchain_packages: vec![],
            package_identity: None,
            ctfe_max_time: project
                .as_ref()
                .map(|p| p.ctfe.max_time)
                .unwrap_or_else(|| CtfeConfig::default().max_time),
            safe: project.as_ref().map(|file| file.safe).unwrap_or_default(),
            mode,
            strict: selected.is_some_and(|target| target.strict),
            std_type: selected.and_then(|target| target.std_type).or_else(|| {
                project
                    .as_ref()
                    .and_then(|project| project.project.std_type)
            }),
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
        self.std_type
            .unwrap_or_else(|| crate::project::StdType::for_mode(self.mode))
            .mode()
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

    pub fn artifact_stems(&self, file: &Path, module: &str) -> Result<Vec<PathBuf>, String> {
        let relative = module_path(module)?;
        if let Some(package) = self.toolchain_package(file) {
            return Ok(vec![
                package
                    .root
                    .join(".compiled/objects")
                    .join(self.std_mode().directory())
                    .join(&self.triplet)
                    .join(&relative),
                self.output.join("packages").join(&relative),
            ]);
        }

        let library = self
            .imports
            .source_roots()
            .into_iter()
            .find(|root| root.canonicalize().is_ok_and(|root| file.starts_with(root)));
        let mode = self.mode;
        let fallback = self
            .build_root
            .join("objects")
            .join(mode.directory())
            .join(&self.triplet)
            .join("lib");
        Ok(if library.is_some() {
            vec![
                self.lib_cache
                    .as_ref()
                    .map(|dir| {
                        dir.parent()
                            .unwrap()
                            .parent()
                            .unwrap()
                            .join(mode.directory())
                            .join(&self.triplet)
                            .join(&relative)
                    })
                    .unwrap_or_else(|| {
                        self.package_root
                            .join("cache/loose")
                            .join(mode.directory())
                            .join(&self.triplet)
                            .join(&relative)
                    }),
                fallback.join(relative),
            ]
        } else {
            vec![self.output.join(relative)]
        })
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

    pub fn is_driver_import(&self, name: &str) -> bool {
        self.requirements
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
        self.packages.clear();
        for package in registry.resolve(&self.package_root, &external, self.mode, &self.triplet)? {
            if package.requirement.kind == packages::PackageType::Driver {
                self.drivers
                    .insert(package.requirement.name, package.library.unwrap());
            } else {
                self.packages.push(package);
            }
        }
        self.toolchain_packages.clear();
        if self.std_type == Some(crate::project::StdType::None) {
            return Ok(());
        }
        for name in ["c_std", "system", "std"] {
            if self.packages.iter().any(|p| p.requirement.name == name) {
                continue;
            }
            if registry
                .packages
                .iter()
                .any(|p| p.name == name && p.version == env!("CARGO_PKG_VERSION"))
            {
                let requirement = crate::packages::Requirement {
                    name: name.into(),
                    version: env!("CARGO_PKG_VERSION").into(),
                    kind: crate::packages::PackageType::Source,
                    link_type: None,
                };
                for package in registry.resolve(
                    &self.package_root,
                    &[requirement],
                    self.std_mode(),
                    &self.triplet,
                )? {
                    if !self
                        .toolchain_packages
                        .iter()
                        .any(|p| p.requirement.name == package.requirement.name)
                    {
                        self.toolchain_packages.push(package);
                    }
                }
            }
        }
        Ok(())
    }
    pub fn package_module_name(&self, file: &Path) -> Option<String> {
        let local = self.package_identity.iter().map(|(root, _)| root);
        let installed = self
            .packages
            .iter()
            .chain(&self.toolchain_packages)
            .map(|package| &package.root);
        for root in local.chain(installed) {
            if let Some(relative) = root
                .canonicalize()
                .ok()
                .and_then(|root| file.strip_prefix(root).ok())
            {
                let relative = relative
                    .strip_prefix(Path::new("targets").join(&self.triplet))
                    .unwrap_or(relative);
                return Some(crate::packages::module_path(relative));
            }
        }
        None
    }
    fn package_source(
        &self,
        root: &Path,
        relative: &Path,
        targeted: bool,
    ) -> Result<PathBuf, String> {
        let directory = if targeted {
            root.join("targets").join(&self.triplet)
        } else {
            root.to_owned()
        };
        let source = directory
            .join(relative)
            .with_extension(mlc_manifest::SOURCE_EXTENSION);
        let declaration = [
            mlc_manifest::C_HEADER_EXTENSION,
            mlc_manifest::TOML_EXTENSION,
        ]
        .into_iter()
        .any(|ext| source.with_extension(ext).is_file());
        if source.is_file() {
            return Ok(source);
        }
        if declaration {
            let symbol = root
                .join(".compiled/declarations")
                .join(&self.triplet)
                .join(relative)
                .with_extension(mlc_manifest::SYMBOL_EXTENSION);
            if !symbol.is_file() {
                return Err(format!(
                    "Package declaration is not prepared. Run mlc setup.\nExpected path: {}",
                    symbol.display()
                ));
            }
            return Ok(symbol);
        }
        Ok(source)
    }
    pub(crate) fn package_import_roots(&self, import: &mlc_syntax::ImportModule) -> Vec<PathBuf> {
        let Some(name) = import.path().first() else {
            return vec![];
        };
        let source_roots = |root: &Path| {
            vec![
                root.to_owned(),
                root.join("targets").join(&self.triplet),
                root.join(".compiled/declarations").join(&self.triplet),
            ]
        };
        if let Some((root, own_name)) = &self.package_identity
            && own_name == name
        {
            return source_roots(root);
        }
        self.packages
            .iter()
            .chain(&self.toolchain_packages)
            .find(|package| &package.requirement.name == name)
            .map(|package| {
                if package.library.is_some() {
                    vec![package.symbols.clone()]
                } else {
                    source_roots(&package.root)
                }
            })
            .unwrap_or_default()
    }

    pub(crate) fn is_package_declaration(&self, file: &Path) -> bool {
        if self
            .package_root
            .join("packages")
            .canonicalize()
            .is_ok_and(|packages| file.starts_with(packages))
        {
            return true;
        }
        self.packages
            .iter()
            .chain(&self.toolchain_packages)
            .any(|package| {
                [&package.root, &package.symbols]
                    .into_iter()
                    .any(|root| root.canonicalize().is_ok_and(|root| file.starts_with(root)))
            })
    }

    pub fn package_import(
        &self,
        importer: &Path,
        import: &mlc_syntax::ImportModule,
    ) -> Result<Option<PathBuf>, String> {
        match self.package_import_at(importer, import, true)? {
            Some(path) => Ok(Some(path)),
            None => self.package_import_at(importer, import, false),
        }
    }

    pub(crate) fn package_import_at(
        &self,
        importer: &Path,
        import: &mlc_syntax::ImportModule,
        targeted: bool,
    ) -> Result<Option<PathBuf>, String> {
        let segments = import.path();
        let Some(first) = segments.first() else {
            return Ok(None);
        };
        if let Some((root, name)) = &self.package_identity
            && first == name
        {
            let relative = segments.iter().collect::<PathBuf>();
            let candidate = self.package_source(root, &relative, targeted)?;
            if candidate.is_file() {
                return candidate
                    .canonicalize()
                    .map(Some)
                    .map_err(|e| e.to_string());
            }
            return Ok(None);
        }
        let contains = |root: &Path| root.canonicalize().is_ok_and(|r| importer.starts_with(r));
        let owner = self
            .packages
            .iter()
            .chain(&self.toolchain_packages)
            .find(|p| contains(&p.root) || contains(&p.symbols));
        let package = self
            .packages
            .iter()
            .chain(&self.toolchain_packages)
            .find(|p| p.requirement.name == *first);
        if let Some(package) = package {
            let permitted = self
                .toolchain_packages
                .iter()
                .any(|p| p.requirement.name == *first)
                || owner
                    .map(|owner| {
                        owner.requirement.name == *first
                            || owner.package.requires.iter().any(|r| r.name == *first)
                    })
                    .unwrap_or_else(|| self.requirements.iter().any(|r| r.name == *first));
            if !permitted {
                return Err(format!(
                    "Package {first} is not a direct dependency of this module"
                ));
            }
            let module = segments.join("::");
            let relative = segments.iter().collect::<PathBuf>();
            let builtin = mlc_core::ast::builtins::BuiltinModule::for_import(segments).is_some();
            if !owner.is_some_and(|owner| owner.requirement.name == *first)
                && !crate::packages::is_public(&package.package.public, &module)
            {
                return Err(format!("Cannot import non-public library module: {module}"));
            }
            let candidate = if package.library.is_some() {
                package
                    .symbols
                    .join(relative)
                    .with_extension(mlc_manifest::SYMBOL_EXTENSION)
            } else {
                self.package_source(&package.root, &relative, targeted)?
            };
            if !candidate.is_file() {
                if builtin || (targeted && package.library.is_none()) {
                    return Ok(None);
                }
                let repair = if package.library.is_some() {
                    "\nRun mlc setup."
                } else {
                    ""
                };
                return Err(format!(
                    "Package module not found\nExpected path: {}{repair}",
                    candidate.display()
                ));
            }
            return candidate
                .canonicalize()
                .map(Some)
                .map_err(|e| e.to_string());
        }
        Ok(None)
    }
}
