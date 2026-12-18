//! Build installed sources as separate libraries; publish installations only after success.
use super::*;
use mlc_builder::{
    artifacts::{self, ObjectMode},
    packages::{self, Binary, LinkType, Package, PackageType, Registry, Source, Variants},
    paths::PathResolver,
    project::ProjectFile,
};
use std::{fs, io::Write, path::PathBuf};
fn contains(root: &Path, path: &Path) -> bool {
    root.canonicalize().is_ok_and(|root| path.starts_with(root))
}
fn library_cli(
    cli: &Cli,
    paths: &PathResolver,
    source_root: &Path,
    name: &str,
    output: PathBuf,
    requires: Vec<mlc_builder::packages::Requirement>,
) -> Cli {
    let mut child = cli.clone();
    child.command = Commands::Build { target: None };
    child.package_requires = Some(requires);
    child.package_ctfe_max_time = Some(paths.ctfe_max_time);
    child.package_std_type = paths.std_type;
    child.package_identity = Some((source_root.to_owned(), name.into()));
    child.output = Some(output);
    child.triplet = Some(paths.triplet.clone());
    child.default_mode = false;
    child.debug = packages::profile(paths.mode) == mlc_builder::project::BuildMode::Debug;
    child.release = !child.debug;
    child.rel_with_info = false;
    child.kind = None;
    child.lib_dirs = paths
        .imports
        .lib_dirs
        .iter()
        .filter_map(|p| p.parent().map(Path::to_owned))
        .collect();
    child
}
fn source_hash(root: &Path) -> Result<String, String> {
    fn visit(root: &Path, path: &Path, files: &mut Vec<(PathBuf, String)>) -> Result<(), String> {
        let mut entries = fs::read_dir(path)
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            let kind = entry.file_type().map_err(|e| e.to_string())?;
            if kind.is_symlink() {
                return Err(format!(
                    "Package sources cannot contain symlinks: {}",
                    path.display()
                ));
            }
            if kind.is_dir() {
                if !entry.file_name().to_string_lossy().starts_with('.')
                    && entry.file_name() != "build"
                    && entry.file_name() != "target"
                {
                    visit(root, &path, files)?;
                }
            } else if path.extension().is_some_and(|e| {
                e == mlc_manifest::SOURCE_EXTENSION
                    || e == mlc_manifest::C_HEADER_EXTENSION
                    || e == mlc_manifest::TOML_EXTENSION
            }) {
                files.push((
                    path.strip_prefix(root).unwrap().to_owned(),
                    artifacts::content_hash(&fs::read(&path).map_err(|e| e.to_string())?),
                ));
            }
        }
        Ok(())
    }
    let mut files = vec![];
    visit(root, root, &mut files)?;
    artifacts::semantic_hash(&files)
}
// Project preparation runs before parallel dispatch. Only remember completed
// driver builds for this invocation, never infer freshness from file existence.
static BUILT_DRIVERS: std::sync::Mutex<std::collections::BTreeSet<PathBuf>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

pub(super) fn driver_built(library: &Path) -> bool {
    BUILT_DRIVERS.lock().unwrap().contains(library)
}

fn prepare_drivers(
    cli: &Cli,
    global: &GlobalConfig,
    paths: &PathResolver,
    progress: &Progress,
) -> Result<(), Report> {
    thread_local! {
        static STACK: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    for (name, entry) in &paths.local_drivers {
        let library = paths.driver_library(name);
        if driver_built(&library) {
            continue;
        }
        STACK.with_borrow_mut(|stack| {
            if stack.contains(name) {
                return Err(format!(
                    "Driver dependency cycle: {} -> {name}",
                    stack.join(" -> ")
                ));
            }
            stack.push(name.clone());
            Ok(())
        })?;
        let mut child = cli.clone();
        child.command = Commands::Build {
            target: Some(name.clone()),
        };
        child.kind = None;
        let built = super::build(
            &child,
            global,
            &paths.project_root,
            entry,
            Some(name),
            TargetKind::Driver,
            progress,
            false,
        );
        STACK.with_borrow_mut(|stack| stack.pop());
        built?;
        BUILT_DRIVERS.lock().unwrap().insert(library);
    }
    Ok(())
}

pub(super) fn prepare(
    cli: &Cli,
    global: &GlobalConfig,
    paths: &mut PathResolver,
    progress: &Progress,
) -> Result<(), Report> {
    prepare_drivers(cli, global, paths, progress)?;
    for i in 0..paths.packages.len() {
        let package = paths.packages[i].clone();
        if package.requirement.kind != PackageType::Source {
            continue;
        }
        if package
            .package
            .source
            .as_ref()
            .is_some_and(|s| s.declaration_only)
        {
            continue;
        }
        let dependencies = paths.packages[..i]
            .iter()
            .filter_map(|p| p.library.as_ref())
            .map(|p| {
                fs::read(p)
                    .map(|b| artifacts::content_hash(&b))
                    .map_err(|e| e.to_string())
            })
            .collect::<Result<Vec<_>, _>>()?;
        let key = artifacts::semantic_hash(&(
            "package-v2",
            mlc_builder::paths::HOST_TRIPLET,
            package
                .profile
                .optimized()
                .then_some(mlc_builder::llvm::OPTIMIZATION_PIPELINE),
            &package.requirement,
            &paths.triplet,
            package.profile.directory(),
            source_hash(&package.root)?,
            dependencies,
            mlc_manifest::BUILD_NUMBER,
        ))?;
        let output = paths.package_root.join("cache/artifacts").join(key);
        let child = library_cli(
            cli,
            paths,
            &package.root,
            &package.requirement.name,
            output.clone(),
            package.package.requires.clone(),
        );
        let kind = if package.requirement.linkage() == Some(LinkType::Shared) {
            TargetKind::Shared
        } else {
            TargetKind::Static
        };
        let library = super::build(
            &child,
            global,
            &package.root,
            &package.root,
            None,
            kind,
            progress,
            false,
        )?
        .ok_or("Source package produced no library")?;
        paths.packages[i].library = Some(
            if kind == TargetKind::Shared && paths.triplet.contains("windows") {
                library.with_extension(mlc_manifest::WINDOWS_LIBRARY_EXTENSION)
            } else {
                library.clone()
            },
        );
        paths.packages[i].runtime = (kind == TargetKind::Shared).then_some(library);
        paths.packages[i].symbols = output
            .join("objects")
            .join(package.profile.directory())
            .join(&paths.triplet);
    }
    Ok(())
}
pub(super) fn link_inputs(paths: &PathResolver, objects: &mut Vec<PathBuf>, kind: TargetKind) {
    objects.retain(|p| {
        !paths
            .packages
            .iter()
            .any(|package| contains(&package.symbols, p))
    });
    if kind == TargetKind::Static {
        return;
    }
    for package in paths.packages.iter().rev() {
        if let Some(library) = &package.library {
            if !objects.contains(library) {
                objects.push(library.clone());
            }
        }
    }
}
pub(super) fn copy_runtimes(paths: &PathResolver, output: &Path) -> Result<(), String> {
    let mut names = std::collections::HashMap::new();
    for package in &paths.packages {
        if let Some(runtime) = &package.runtime {
            let name = runtime.file_name().ok_or("Runtime has no filename")?;
            let bytes = fs::read(runtime).map_err(|e| e.to_string())?;
            let hash = artifacts::content_hash(&bytes);
            if names
                .insert(name.to_owned(), hash.clone())
                .is_some_and(|old| old != hash)
            {
                return Err(format!(
                    "Conflicting package runtime filename: {}",
                    name.to_string_lossy()
                ));
            }
            let target = output.join(name);
            if target != *runtime && fs::read(&target).ok().as_deref() != Some(bytes.as_slice()) {
                let mut staged =
                    tempfile::NamedTempFile::new_in(output).map_err(|e| e.to_string())?;
                staged.write_all(&bytes).map_err(|e| e.to_string())?;
                staged.persist(target).map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(())
}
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
fn rewrite_artifacts(
    directory: &Path,
    old_source: &Path,
    new_source: &Path,
    binary: bool,
) -> Result<(), String> {
    let normalized = old_source
        .canonicalize()
        .unwrap_or_else(|_| old_source.to_owned());
    let old_source = normalized.as_path();
    for entry in fs::read_dir(directory).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
            rewrite_artifacts(&path, old_source, new_source, binary)?;
        } else if path
            .extension()
            .is_some_and(|e| e == mlc_manifest::SYMBOL_EXTENSION)
        {
            let mut manifest: artifacts::Manifest =
                artifacts::from_binary(&fs::read(&path).map_err(|e| e.to_string())?)?;
            if let Ok(relative) = Path::new(&manifest.config.source_file).strip_prefix(old_source) {
                manifest.config.source_file = new_source.join(relative).to_string_lossy().into();
            }
            if binary {
                manifest.config.object = ObjectMode::Only;
            }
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
pub(super) fn install(
    cli: &Cli,
    root: &Path,
    target: &str,
    representation: crate::cli::InstallType,
    progress: &Progress,
) -> Result<i32, Report> {
    let project = ProjectFile::load(root)?.ok_or("mlc install requires Project.toml")?;
    let target = project
        .project
        .targets
        .iter()
        .find(|t| t.name == target)
        .ok_or("No matching library target")?;
    if target.kind == TargetKind::Bin {
        return Err("mlc install requires a lib, static, shared or driver target".into());
    }
    packages::component(&target.name)?;
    packages::version(&project.project.version)?;
    let global = match &cli.config {
        Some(path) => GlobalConfig::load(&root.join(path))?,
        None => GlobalConfig::load_default()?,
    };
    let executable = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut paths = PathResolver::new(&executable, root, Some(&target.name), &global)?;
    if !paths.driver
        && let Some(triplet) = &cli.triplet
    {
        paths.triplet = triplet.clone();
    }
    paths.configure_output(
        paths.build_root.clone(),
        if paths.driver {
            paths.mode
        } else {
            packages::profile(cli.build_mode(paths.mode))
        },
    );
    if !cli.lib_dirs.is_empty() {
        paths.imports.lib_dirs = cli
            .lib_dirs
            .iter()
            .map(|p| root.join(p).join(&paths.triplet))
            .collect();
    }
    paths.resolve_packages()?;
    let representation = match representation {
        crate::cli::InstallType::Source if paths.driver => PackageType::Driver,
        _ if paths.driver => return Err("A Driver cannot be installed as a runtime library".into()),
        crate::cli::InstallType::Source => PackageType::Source,
        crate::cli::InstallType::Static => PackageType::Static,
        crate::cli::InstallType::Shared => PackageType::Shared,
    };
    let parent = paths
        .package_root
        .join("packages")
        .join(&target.name)
        .join(&project.project.version);
    let parent = if representation == PackageType::Source {
        parent
    } else {
        parent.join(paths.mode.directory())
    };
    let destination = parent.join(representation.directory());
    if destination.exists() {
        return Err(format!("Package representation already installed: {}. Increase Project.Version to publish changed sources.",destination.display()).into());
    }
    fs::create_dir_all(&parent).map_err(|e| e.to_string())?;
    let stage = tempfile::Builder::new()
        .prefix(".install-")
        .tempdir_in(&parent)
        .map_err(|e| e.to_string())?;
    let source = target.source_path(root);
    let (publish, artifact) = if representation == PackageType::Driver {
        let artifact = super::build(
            cli,
            &global,
            root,
            &source,
            Some(&target.name),
            TargetKind::Driver,
            progress,
            false,
        )?
        .ok_or("Driver build produced no host library")?;
        let contract = artifact.with_extension(mlc_manifest::SYMBOL_EXTENSION);
        for file in [&artifact, &contract] {
            fs::copy(file, stage.path().join(file.file_name().unwrap()))
                .map_err(|e| format!("{}: {e}", file.display()))?;
        }
        (stage.path().to_owned(), artifact)
    } else {
        let source_root = if source.is_dir() {
            source.as_path()
        } else {
            source
                .parent()
                .ok_or("Library source has no parent directory")?
        };
        let mut files = std::collections::BTreeSet::new();
        files.extend(
            packages::module_inputs(source_root, &target.name, "")?
                .into_iter()
                .map(|(_, file, _)| file),
        );
        let targets = source_root.join("targets");
        if targets.is_dir() {
            for directory in fs::read_dir(targets).map_err(|e| e.to_string())? {
                let directory = directory.map_err(|e| e.to_string())?;
                if directory.file_type().map_err(|e| e.to_string())?.is_dir() {
                    files.extend(
                        packages::module_inputs(
                            source_root,
                            &target.name,
                            &directory.file_name().to_string_lossy(),
                        )?
                        .into_iter()
                        .map(|(_, file, _)| file),
                    );
                }
            }
        }
        for file in files {
            let relative = file.strip_prefix(source_root).map_err(|e| e.to_string())?;
            let to = stage.path().join(relative);
            fs::create_dir_all(to.parent().unwrap()).map_err(|e| e.to_string())?;
            fs::copy(&file, to).map_err(|e| e.to_string())?;
        }
        let output = stage.path().join(".compiled");
        let child = library_cli(
            cli,
            &paths,
            stage.path(),
            &target.name,
            output.clone(),
            target.requires.clone(),
        );
        let kind = if representation == PackageType::Shared {
            TargetKind::Shared
        } else {
            TargetKind::Static
        };
        let artifact = super::build(
            &child,
            &global,
            stage.path(),
            stage.path(),
            None,
            kind,
            progress,
            false,
        )?
        .ok_or("Installation build produced no library")?;
        let symbols = output
            .join("objects")
            .join(paths.mode.directory())
            .join(&paths.triplet);
        let publish = if representation == PackageType::Source {
            rewrite_artifacts(&symbols, stage.path(), &destination, false)?;
            stage.path().to_owned()
        } else {
            let publish = stage.path().join(".publish");
            fs::create_dir(&publish).map_err(|e| e.to_string())?;
            let modules = publish.join("modules");
            fs::create_dir(&modules).map_err(|e| e.to_string())?;
            let entry_symbols = symbols
                .join(&target.name)
                .with_extension(mlc_manifest::SYMBOL_EXTENSION);
            for suffix in [
                mlc_manifest::SYMBOL_EXTENSION,
                mlc_manifest::DOC_EXTENSION,
                mlc_manifest::COFF_OBJECT_EXTENSION,
                mlc_manifest::UNIX_OBJECT_EXTENSION,
                mlc_manifest::GENERIC_EXTENSION,
                mlc_manifest::CTFE_EXTENSION,
                mlc_manifest::PDB_EXTENSION,
            ] {
                let file = entry_symbols.with_extension(suffix);
                if file.is_file() {
                    fs::copy(&file, modules.join(file.file_name().unwrap()))
                        .map_err(|e| e.to_string())?;
                }
            }
            let nested = symbols.join(&target.name);
            if nested.is_dir() {
                copy_tree(&nested, &modules.join(&target.name))?;
            }
            rewrite_artifacts(&modules, stage.path(), &destination, true)?;
            fs::copy(&artifact, publish.join(artifact.file_name().unwrap()))
                .map_err(|e| e.to_string())?;
            if kind == TargetKind::Shared && paths.triplet.contains("windows") {
                let import = artifact.with_extension(mlc_manifest::WINDOWS_LIBRARY_EXTENSION);
                fs::copy(&import, publish.join(import.file_name().unwrap()))
                    .map_err(|e| e.to_string())?;
            }
            publish
        };
        (publish, artifact)
    };
    fs::create_dir_all(&paths.package_root).map_err(|e| e.to_string())?;
    let lock_path = paths.package_root.join("packages/packages.toml.lock");
    let _lock_file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&lock_path)
        .map_err(|e| format!("Cannot lock {}: {e}", lock_path.display()))?;
    drop(_lock_file);
    let _lock = CatalogueLock(lock_path);
    let mut registry = Registry::load(&paths.package_root)?;
    let index = if let Some(index) = registry
        .packages
        .iter()
        .position(|p| p.name == target.name && p.version == project.project.version)
    {
        if registry.packages[index].requires != target.requires
            || registry.packages[index].public != target.public
        {
            return Err(
                "Package representations must declare the same dependencies and public modules"
                    .into(),
            );
        }
        index
    } else {
        registry.packages.push(Package {
            name: target.name.clone(),
            version: project.project.version.clone(),
            requires: target.requires.clone(),
            public: target.public.clone(),
            source: None,
            debug: None,
            release: None,
        });
        registry.packages.len() - 1
    };
    if representation == PackageType::Source {
        registry.packages[index].source = Some(Source {
            triplet: None,
            declaration_only: false,
        });
    } else {
        let profile = if paths.mode == mlc_builder::project::BuildMode::Release {
            &mut registry.packages[index].release
        } else {
            &mut registry.packages[index].debug
        };
        let variants = profile.get_or_insert_with(Variants::default);
        match representation {
            PackageType::Source => unreachable!(),
            PackageType::Driver => {
                let library = PathBuf::from(artifact.file_name().unwrap());
                variants.driver = Some(Binary {
                    symbols: library.with_extension(mlc_manifest::SYMBOL_EXTENSION),
                    library,
                    runtime: None,
                    triplet: paths.triplet.clone(),
                })
            }
            PackageType::Static => {
                variants.static_lib = Some(Binary {
                    library: artifact.file_name().unwrap().into(),
                    symbols: "modules".into(),
                    runtime: None,
                    triplet: paths.triplet.clone(),
                })
            }
            PackageType::Shared => {
                variants.shared = Some(Binary {
                    library: if paths.triplet.contains("windows") {
                        artifact
                            .with_extension(mlc_manifest::WINDOWS_LIBRARY_EXTENSION)
                            .file_name()
                            .unwrap()
                            .into()
                    } else {
                        artifact.file_name().unwrap().into()
                    },
                    symbols: "modules".into(),
                    runtime: Some(artifact.file_name().unwrap().into()),
                    triplet: paths.triplet.clone(),
                })
            }
        }
    }
    registry.validate()?;
    fs::rename(&publish, &destination).map_err(|e| e.to_string())?;
    if let Err(error) = registry.save(&paths.package_root) {
        let _ = fs::rename(&destination, &publish);
        return Err(error.into());
    }
    crate::output::artifact("package", &destination);
    crate::output::info(format!(
        "Installed {} {} ({}/{:?}) at {}",
        target.name,
        project.project.version,
        paths.mode.directory(),
        representation,
        destination.display()
    ));
    Ok(0)
}
