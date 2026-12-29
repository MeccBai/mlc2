//! Publish the complete package (or a second profile) with a single directory rename.
use super::*;
use mlc_builder::{
    artifacts::ObjectMode,
    packages::{
        self, Binary, InstalledTarget, Package, PackageType, Registry, Requirement, Source,
        Variants,
    },
    project::{BuildMode, ProjectFile, ProjectPackage, Target},
};
use std::collections::BTreeMap;

fn copy_tree(source: &Path, destination: &Path) -> Result<(), String> {
    fs::create_dir_all(destination).map_err(|e| e.to_string())?;
    for entry in fs::read_dir(source).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        if kind.is_symlink() {
            return Err("Package artifacts cannot contain symlinks".into());
        }
        if kind.is_dir() {
            copy_tree(&entry.path(), &destination.join(entry.file_name()))?;
        } else {
            fs::copy(entry.path(), destination.join(entry.file_name()))
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn rewrite_artifacts(directory: &Path, old_source: &Path, new_source: &Path) -> Result<(), String> {
    for entry in fs::read_dir(directory).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
            rewrite_artifacts(&path, old_source, new_source)?;
        } else if path
            .extension()
            .is_some_and(|e| e == mlc_manifest::SYMBOL_EXTENSION)
        {
            let mut manifest: artifacts::Manifest =
                artifacts::from_binary(&fs::read(&path).map_err(|e| e.to_string())?)?;
            if let Ok(relative) = Path::new(&manifest.config.source_file).strip_prefix(old_source) {
                manifest.config.source_file = new_source.join(relative).to_string_lossy().into();
            }
            manifest.config.object = ObjectMode::Only;
            if let Some(expected) = &manifest.config.ctfe_hash {
                let host = path.with_extension(mlc_manifest::CTFE_EXTENSION);
                let bytes = fs::read(&host).map_err(|e| format!("{}: {e}", host.display()))?;
                if artifacts::content_hash(&bytes) != *expected {
                    return Err(format!("CTFE artifact hash mismatch: {}", host.display()));
                }
            }
            if let Some(name) = &manifest.config.generic {
                let generic = path.parent().unwrap().join(name);
                let mut bundle: artifacts::GenericBundle =
                    artifacts::from_binary(&fs::read(&generic).map_err(|e| e.to_string())?)?;
                bundle.source_file = manifest.config.source_file.clone();
                let bytes = artifacts::to_binary(&bundle)?;
                manifest.config.generic_file_hash = Some(artifacts::content_hash(&bytes));
                fs::write(&generic, bytes).map_err(|e| e.to_string())?;
            }
            fs::write(&path, artifacts::to_binary(&manifest)?).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

struct CatalogueLock(PathBuf);
impl Drop for CatalogueLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn io(error: std::io::Error) -> String {
    error.to_string()
}

fn copy_file(file: &Path, directory: &Path) -> Result<PathBuf, String> {
    let name = file.file_name().unwrap();
    fs::copy(file, directory.join(name)).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(name.into())
}

// Use the same module selection rules as discovery, retaining all triplet overrides.
// Keys are the relative source filenames after applying the package namespace.
fn inputs(root: &Path, name: &str) -> Result<BTreeMap<PathBuf, PathBuf>, String> {
    if !root.is_dir() {
        return Err(format!(
            "Package source directory not found: {}",
            root.display()
        ));
    }
    let mut files = BTreeMap::new();
    let mut collect = |triplet: &str| -> Result<(), String> {
        for (_, file, targeted) in packages::module_inputs(root, name, triplet)? {
            if targeted == triplet.is_empty() {
                continue;
            }
            if file.is_symlink() {
                return Err(format!(
                    "Package sources cannot be symlinks: {}",
                    file.display()
                ));
            }
            files.insert(file.strip_prefix(root).unwrap().to_owned(), file);
        }
        Ok(())
    };
    collect("")?;
    let targets = root.join("targets");
    if targets.is_dir() {
        for dir in fs::read_dir(targets).map_err(io)? {
            let dir = dir.map_err(io)?;
            if dir.file_type().map_err(io)?.is_dir() {
                collect(
                    dir.file_name()
                        .to_str()
                        .ok_or("Invalid target directory name")?,
                )?;
            }
        }
    }
    Ok(files)
}

fn materialize(files: &BTreeMap<PathBuf, PathBuf>, root: &Path, name: &str) -> Result<(), String> {
    if files.is_empty() {
        return Err(format!("No source modules for {name}"));
    }
    for (relative, file) in files {
        let to = root.join(relative);
        fs::create_dir_all(to.parent().unwrap()).map_err(io)?;
        fs::copy(file, &to).map_err(|e| format!("{}: {e}", file.display()))?;
    }
    Ok(())
}

fn stage_library(root: &Path, package: &str, target: &str, stage: &Path) -> Result<(), String> {
    let mut files = inputs(root, target)?;
    if target != package {
        // A target foo from src/foo.mml becomes pkg::foo. Compile under that
        // name so linker symbols, generics and imports agree with its installed path.
        files = files
            .into_iter()
            .map(|(relative, source)| {
                let path = if relative.starts_with("targets") {
                    let mut parts = relative.components();
                    let prefix = parts.by_ref().take(2).collect::<PathBuf>();
                    prefix.join(package).join(parts.as_path())
                } else {
                    Path::new(package).join(relative)
                };
                (path, source)
            })
            .collect();
    }
    materialize(&files, stage, target)
}

fn publish_modules(
    output: &Path,
    modules: &Path,
    name: &str,
    source: &Path,
    destination: &Path,
) -> Result<(), String> {
    fs::create_dir_all(modules).map_err(io)?;
    let entry = output.join(name);
    for suffix in [
        mlc_manifest::SYMBOL_EXTENSION,
        mlc_manifest::DOC_EXTENSION,
        mlc_manifest::COFF_OBJECT_EXTENSION,
        mlc_manifest::UNIX_OBJECT_EXTENSION,
        mlc_manifest::GENERIC_EXTENSION,
        mlc_manifest::CTFE_EXTENSION,
        mlc_manifest::PDB_EXTENSION,
    ] {
        let file = entry.with_extension(suffix);
        if file.is_file() {
            copy_file(&file, modules)?;
        }
    }
    if entry.is_dir() {
        copy_tree(&entry, &modules.join(name))?;
    }
    rewrite_artifacts(modules, &source.canonicalize().map_err(io)?, destination)
}

struct Installation<'a> {
    cli: &'a Cli,
    root: &'a Path,
    global: &'a GlobalConfig,
    progress: &'a Progress,
    package: &'a ProjectPackage,
    destination: &'a Path,
}

impl Installation<'_> {
    fn build_target(
        &self,
        target: &Target,
        mode: BuildMode,
        publish: &Path,
    ) -> Result<InstalledTarget, Report> {
        let name = &target.name;
        let mut child = self.cli.clone();
        child.command = Commands::Build {
            target: Some(name.clone()),
        };
        child.kind = None;
        child.default_mode = false;
        child.rel_with_info = false;
        child.debug = mode == BuildMode::Debug;
        child.release = mode == BuildMode::Release;
        child.package_requires = Some(dependencies(&self.package.requires, &target.requires)?);
        let work = tempfile::tempdir().map_err(io)?;
        let output = work.path().join("build");
        let source = target.source_path(self.root);
        let entry = if target.kind == TargetKind::Driver {
            source
        } else {
            let stage = work.path().join("source");
            stage_library(&source, &self.package.name, name, &stage)?;
            child.package_identity = Some((stage.clone(), self.package.name.clone()));
            stage
        };
        child.output = Some(output);
        let paths = crate::driver::build::prepare(
            &child,
            self.global,
            self.root,
            Some(name),
            self.progress,
        )?;
        let triplet = paths.triplet.clone();
        let symbols = paths.output.clone();
        let artifact = crate::driver::build::prepared(
            &child,
            paths,
            &entry,
            Some(name),
            target.kind,
            self.progress,
            false,
        )?
        .ok_or("Installation build produced no library")?;
        fs::create_dir_all(publish).map_err(io)?;
        let file = copy_file(&artifact, publish)?;
        let kind = match target.kind {
            TargetKind::Static => PackageType::Static,
            TargetKind::Shared => PackageType::Shared,
            TargetKind::Driver => PackageType::Driver,
            TargetKind::Bin => unreachable!("package targets are validated by ProjectFile"),
        };
        let symbols = if target.kind == TargetKind::Driver {
            copy_file(
                &artifact.with_extension(mlc_manifest::SYMBOL_EXTENSION),
                publish,
            )?
        } else {
            publish_modules(
                &symbols,
                &publish.join("modules"),
                &self.package.name,
                &entry,
                &self.destination.join(mode.directory()).join(name),
            )?;
            "modules".into()
        };
        let library = if target.kind == TargetKind::Shared && triplet.contains("windows") {
            copy_file(
                &artifact.with_extension(mlc_manifest::WINDOWS_LIBRARY_EXTENSION),
                publish,
            )?
        } else {
            file.clone()
        };
        Ok(InstalledTarget {
            name: name.clone(),
            kind,
            binary: Binary {
                symbols,
                library,
                triplet,
                runtime: (target.kind == TargetKind::Shared).then_some(file),
            },
        })
    }
}

fn dependencies(first: &[Requirement], second: &[Requirement]) -> Result<Vec<Requirement>, String> {
    let mut result = first.to_vec();
    for req in second {
        if let Some(old) = result.iter().find(|r| r.name == req.name) {
            if req != old {
                return Err(format!("Conflicting requirements for package {}", req.name));
            }
        } else {
            result.push(req.clone())
        }
    }
    Ok(result)
}

pub(in crate::driver) fn install(
    cli: &Cli,
    root: &Path,
    name: &str,
    progress: &Progress,
) -> Result<i32, Report> {
    let project = ProjectFile::load(root)?
        .ok_or("mlc install requires Project.toml")?
        .project;
    let package = project
        .packages
        .iter()
        .find(|p| p.name == name)
        .ok_or_else(|| format!("Unknown package: {name}"))?;
    packages::version(&project.version)?;
    let executable = std::env::current_exe().map_err(io)?;
    let installation = packages::installation(&executable);
    let parent = installation.join("packages").join(name);
    let destination = parent.join(&project.version);
    let targets = package
        .targets
        .iter()
        .map(|target| project.targets.iter().find(|t| &t.name == target).unwrap())
        .collect::<Vec<_>>();
    let mut requires = package.requires.clone();
    let mut mode = None;
    for target in &targets {
        requires = dependencies(&requires, &target.requires)?;
        let profile = if target.kind == TargetKind::Driver {
            BuildMode::Release
        } else {
            packages::profile(
                cli.build_mode(
                    target
                        .profile
                        .or(target.mode)
                        .or(project.mode)
                        .unwrap_or_default(),
                ),
            )
        };
        if mode.replace(profile).is_some_and(|p| p != profile) {
            return Err("All targets in a package must use the same profile".into());
        }
    }
    if destination.exists() && mode.is_none_or(|m| destination.join(m.directory()).exists()) {
        return Err(format!(
            "Package {name} {} already installed. Increase Project.Version.",
            project.version
        )
        .into());
    }
    fs::create_dir_all(&parent).map_err(io)?;
    let stage = tempfile::Builder::new()
        .prefix(".install-")
        .tempdir_in(&parent)
        .map_err(io)?;
    let source = if let Some(source) = &package.source {
        let files = inputs(&root.join(source), name)?;
        materialize(&files, &stage.path().join("source"), name)?;
        Some(Source {
            declaration_only: !files.keys().any(|path| {
                path.extension()
                    .is_some_and(|ext| ext == mlc_manifest::SOURCE_EXTENSION)
            }),
            triplet: None,
        })
    } else {
        None
    };
    let mut entry = Package {
        name: name.into(),
        version: project.version.clone(),
        requires,
        public: package.public.clone(),
        source,
        debug: None,
        release: None,
    };
    if let Some(profile) = mode {
        let global = match &cli.config {
            Some(path) => GlobalConfig::load(&root.join(path))?,
            None => GlobalConfig::load_default()?,
        };
        let context = Installation {
            cli,
            root,
            global: &global,
            progress,
            package,
            destination: &destination,
        };
        let folder = stage.path().join(profile.directory());
        let mut variants = Variants::default();
        for target in targets {
            variants.targets.push(context.build_target(
                target,
                profile,
                &folder.join(&target.name),
            )?);
        }
        *profile_slot(&mut entry, profile) = Some(variants);
    }
    publish(&installation, stage.path(), &destination, entry, mode)?;
    crate::output::artifact("package", &destination);
    crate::output::info(format!(
        "Installed {name} {} at {}",
        project.version,
        destination.display()
    ));
    Ok(0)
}

fn profile_slot(package: &mut Package, mode: BuildMode) -> &mut Option<Variants> {
    if mode == BuildMode::Release {
        &mut package.release
    } else {
        &mut package.debug
    }
}

fn source_digest(root: &Path, name: &str) -> Result<BTreeMap<PathBuf, String>, String> {
    inputs(root, name)?
        .into_iter()
        .map(|(rel, file)| Ok((rel, artifacts::content_hash(&fs::read(file).map_err(io)?))))
        .collect()
}

fn publish(
    installation: &Path,
    stage: &Path,
    destination: &Path,
    mut entry: Package,
    mode: Option<BuildMode>,
) -> Result<(), String> {
    let lock_path = installation.join("packages/packages.toml.lock");
    let guard = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&lock_path)
        .map_err(|e| format!("Cannot lock {}: {e}", lock_path.display()))?;
    drop(guard);
    let _lock = CatalogueLock(lock_path);
    let mut registry = Registry::load(installation)?;
    let (from, to) = if let Some(old) = registry
        .packages
        .iter_mut()
        .find(|p| p.name == entry.name && p.version == entry.version)
    {
        let mode = mode.ok_or("Package already installed")?;
        if profile_slot(old, mode).is_some() {
            return Err("Package profile already installed".into());
        }
        if old.public != entry.public
            || old.requires != entry.requires
            || old.source != entry.source
            || (entry.source.is_some()
                && source_digest(&destination.join("source"), &entry.name)?
                    != source_digest(&stage.join("source"), &entry.name)?)
        {
            return Err("Package contents changed. Increase Project.Version.".into());
        }
        *profile_slot(old, mode) = profile_slot(&mut entry, mode).take();
        (
            stage.join(mode.directory()),
            destination.join(mode.directory()),
        )
    } else {
        registry.packages.push(entry);
        (stage.to_owned(), destination.to_owned())
    };
    if to.exists() {
        return Err(format!(
            "Package destination already exists: {}",
            to.display()
        ));
    }
    registry.validate()?;
    fs::rename(&from, &to).map_err(io)?;
    if let Err(error) = registry.save(installation) {
        fs::rename(&to, &from)
            .map_err(|e| format!("{error}; rollback failed at {}: {e}", to.display()))?;
        return Err(error);
    }
    Ok(())
}
