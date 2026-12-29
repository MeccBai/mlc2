//! One dependency snapshot per target/profile. Only successful links publish it.
mod measurements;
mod storage;
mod validation;
use super::{Progress, cache};
use mlc_builder::{
    artifacts::{ObjectMode, content_hash, link_input_hash, semantic_hash},
    paths::PathResolver,
    plan::{self, BuildPlan, TargetInput},
    schedule::{BuildReport, NodeResult},
};
use mlc_syntax::ImportModule;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Serialize, Deserialize)]
struct Index {
    targets: BTreeMap<String, Snapshot>,
}

#[derive(Serialize, Deserialize)]
struct Snapshot {
    entry: PathBuf,
    output: PathBuf,
    triplet: String,
    notices: Vec<String>,
    config: String,
    modules: Vec<Module>,
    products: BTreeMap<PathBuf, Option<String>>,
    stamps: BTreeMap<PathBuf, Stamp>,
    directories: BTreeMap<PathBuf, Directory>,
    link: String,
    objects: usize,
    declarations: usize,
    warnings: Vec<Warning>,
}

#[derive(Serialize, Deserialize)]
struct Module {
    #[serde(skip)]
    publishes_host: bool,
    #[serde(skip)]
    project_source: bool,
    name: String,
    file: Option<PathBuf>,
    source: String,
    interface: String,
    generic: String,
    object: Option<String>,
    group: Option<PathBuf>,
    imports: BTreeMap<String, usize>,
    requires: Vec<usize>,
    reexports: Vec<usize>,
    products: Vec<PathBuf>,
}

#[derive(Serialize, Deserialize)]
struct Warning {
    project_source: bool,
    message: String,
    file: PathBuf,
    span: std::ops::Range<usize>,
}

pub(super) struct Dependencies {
    previous: Option<Snapshot>,
    pub resolved: plan::ResolvedImports,
    verified: BTreeMap<PathBuf, Stamp>,
    dirty: std::collections::HashSet<PathBuf>,
    started: SystemTime,
    path: PathBuf,
    target: String,
    entry: PathBuf,
    output: PathBuf,
    triplet: String,
    config: String,
}

#[derive(Serialize, Deserialize, PartialEq)]
struct Directory {
    modified: Option<SystemTime>,
    edges: Vec<(usize, String)>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Stamp {
    modified: SystemTime,
    size: u64,
}

impl Stamp {
    fn read(path: &Path) -> Result<Option<Self>, String> {
        match fs::metadata(path) {
            Ok(meta) => Ok(Some(Self {
                modified: meta
                    .modified()
                    .map_err(|e| format!("{}: {e}", path.display()))?,
                size: meta.len(),
            })),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }
}

impl Snapshot {
    fn files(&self) -> impl Iterator<Item = (&Path, Option<&str>)> {
        self.modules
            .iter()
            .filter_map(|m| m.file.as_deref().map(|p| (p, Some(m.source.as_str()))))
            .chain(
                self.products
                    .iter()
                    .map(|(p, h)| (p.as_path(), h.as_deref())),
            )
    }
}

fn hash(path: &Path) -> Result<Option<String>, String> {
    hash_with(path, content_hash)
}

fn hash_with(path: &Path, digest: fn(&[u8]) -> String) -> Result<Option<String>, String> {
    Ok(read_bytes(path)?.map(|bytes| digest(&bytes)))
}

fn read_bytes(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

impl Dependencies {
    pub fn new(
        paths: &PathResolver,
        entry: &Path,
        artifact: &Path,
        options: impl Serialize,
    ) -> Result<Self, String> {
        let entry = entry
            .canonicalize()
            .map_err(|e| format!("{}: {e}", entry.display()))?;
        let target = semantic_hash(&(&entry, artifact, &paths.triplet, paths.mode))?;
        let packages = paths
            .packages
            .iter()
            .chain(&paths.toolchain_packages)
            .map(|p| {
                (
                    &p.root,
                    &p.target,
                    p.requirement.kind,
                    &p.symbols,
                    &p.library,
                    &p.runtime,
                    p.profile,
                    &p.package.requires,
                    &p.package.public,
                )
            })
            .collect::<Vec<_>>();
        let roots = if let Some((root, name)) = &paths.package_identity {
            mlc_builder::packages::module_inputs(root, name, &paths.triplet)?
        } else {
            Vec::new()
        };
        let config = semantic_hash(&(
            "project-triplet-universal-v8-cgu",
            super::SEMANTIC_REVISION,
            mlc_ctfe::HOST_ABI,
            mlc_builder::paths::HOST_TRIPLET,
            roots,
            options,
            &paths.project_root,
            &paths.imports.lib_dirs,
            paths.safe(),
            paths.std_mode(),
            paths.ctfe_max_time,
            &paths.lib_cache,
            &paths.lib_fallback,
            (&paths.requirements, packages),
        ))?;
        let path = paths.build_root.join(mlc_manifest::DEPS_FILE);
        let previous = storage::read(&path)?
            .targets
            .remove(&target)
            .filter(|s| s.config == config);
        Ok(Self {
            previous,
            resolved: Default::default(),
            verified: Default::default(),
            dirty: Default::default(),
            started: SystemTime::now(),
            path,
            target,
            output: artifact.to_owned(),
            triplet: paths.triplet.clone(),
            entry,
            config,
        })
    }

    pub fn hit(
        &mut self,
        paths: &PathResolver,
        progress: &Progress,
    ) -> Result<bool, mlc_diagnostic::Report> {
        if !self.validate(paths)? {
            return Ok(false);
        }
        let snapshot = self.previous.as_ref().unwrap();
        let mut errors = Vec::new();
        for w in &snapshot.warnings {
            let source = fs::read_to_string(&w.file).map_err(|e| e.to_string())?;
            let diagnostic = mlc_diagnostic::Diagnostic::warning(w.message.clone()).at(
                w.file.to_string_lossy(),
                source,
                w.span.clone(),
            );
            crate::output::source_warning(
                paths.strict && w.project_source,
                diagnostic,
                &mut errors,
            );
        }
        if !errors.is_empty() {
            return Err(mlc_diagnostic::Report::new(errors));
        }
        for notice in &snapshot.notices {
            crate::output::warning(notice.clone());
        }
        progress.reused(snapshot.objects, snapshot.declarations);
        Ok(true)
    }

    /// A changed source can invalidate the build without changing the linker or its libraries.
    pub fn link_hash(previous: Option<&Self>, path: &Path) -> Result<String, String> {
        if let Some(snapshot) = previous.and_then(|deps| deps.previous.as_ref())
            && let Some(Some(digest)) = snapshot.products.get(path)
            && let Some(stamp) = snapshot.stamps.get(path)
            && Stamp::read(path)?.as_ref() == Some(stamp)
        {
            return Ok(digest.clone());
        }
        hash_with(path, link_input_hash)?
            .ok_or_else(|| format!("Missing link input: {}", path.display()))
    }

    pub fn groups(&self) -> BTreeMap<&PathBuf, Vec<&PathBuf>> {
        let mut groups = BTreeMap::<_, Vec<_>>::new();
        for module in self.previous.iter().flat_map(|s| &s.modules) {
            if let (Some(group), Some(path)) = (&module.group, &module.file) {
                groups.entry(group).or_default().push(path);
            }
        }
        groups
    }

    pub fn capture(&self, plan: &BuildPlan) -> Pending {
        Pending(
            plan.targets
                .iter()
                .map(|t| Module {
                    publishes_host: t.ctfe.is_some(),
                    project_source: t.project_source,
                    name: t.module_name.clone(),
                    file: (!matches!(t.input, TargetInput::Builtin(_))).then(|| t.file.clone()),
                    source: match &t.input {
                        TargetInput::Source { text, .. } => content_hash(text.as_bytes()),
                        _ => String::new(),
                    },
                    imports: t
                        .imports
                        .iter()
                        .map(|(path, id)| (path.join("::"), id.0))
                        .collect(),
                    requires: t.requires.iter().map(|id| id.0).collect(),
                    reexports: t.reexports.iter().map(|id| id.0).collect(),
                    products: Vec::new(),
                    interface: String::new(),
                    generic: String::new(),
                    object: None,
                    group: None,
                })
                .collect(),
        )
    }

    pub fn prepare(
        self,
        paths: &PathResolver,
        pending: Pending,
        report: &BuildReport,
        objects: Vec<(PathBuf, String)>,
        supplement: Option<&Path>,
        link: &str,
    ) -> Result<Prepared, String> {
        let mut products = BTreeMap::new();
        let mut modules = pending.0;
        let mut checks = usize::from(supplement.is_some());
        let mut declarations = 0;
        let previous: std::collections::HashMap<_, _> = self
            .previous
            .iter()
            .flat_map(|s| {
                s.modules
                    .iter()
                    .filter_map(move |m| Some((m.file.as_ref()?, (m, s))))
            })
            .collect();
        let mut retained = std::collections::HashSet::new();
        for (module, result) in modules.iter_mut().zip(&report.results) {
            let Some(artifact) = result.artifact() else {
                declarations += 1;
                continue;
            };
            let file = module.file.as_ref().unwrap();
            if artifact.path.parent() == Some(paths.output.join(".cgu").as_path()) {
                module.group = Some(artifact.path.clone());
            }
            let declaration = matches!(result, NodeResult::Declaration(_));
            if declaration {
                declarations += 1;
            } else {
                checks += 1;
            }
            if !matches!(result, NodeResult::Built(_))
                && !module.publishes_host
                && let Some(&(old, snapshot)) = previous.get(file)
                && old.group == module.group
                && !self.dirty.contains(file)
                && (declaration || old.source == module.source)
                && old.products.iter().all(|path| !self.dirty.contains(path))
            {
                module.source.clone_from(&old.source);
                module.interface.clone_from(&old.interface);
                module.generic.clone_from(&old.generic);
                module.object.clone_from(&old.object);
                module.products.clone_from(&old.products);
                retained.insert(file.clone());
                for path in &old.products {
                    retained.insert(path.clone());
                    products.insert(path.clone(), snapshot.products[path].clone());
                }
                continue;
            }
            let mut record = |path: PathBuf, hash| {
                module.products.push(path.clone());
                products.insert(path, hash);
            };
            let meta = &artifact.manifest.config;
            let signature = artifact.manifest.dependency_hash()?;
            module.interface = signature.symbols_hash;
            module.generic = signature.generic_hash;
            module.object = artifact.object_hash.clone();
            if (declaration || module.publishes_host)
                && let Some(digest) = &meta.ctfe_hash
            {
                record(
                    artifact.path.with_extension(mlc_manifest::CTFE_EXTENSION),
                    Some(digest.clone()),
                );
            }
            // A source module has a single authoritative input. Its generated
            // files are validated by the worker only when compilation is needed.
            if !declaration {
                continue;
            }
            module.source = hash(&artifact.path)?.ok_or("Missing symbol artifact after build")?;
            if meta.object == ObjectMode::Source {
                record(
                    PathBuf::from(&meta.source_file),
                    Some(meta.file_hash.clone()),
                );
            }
            if let Some(name) = &meta.generic {
                record(
                    artifact.path.with_file_name(name),
                    meta.generic_file_hash.clone(),
                );
            }
            if let Some(path) = &artifact.object {
                record(path.clone(), artifact.object_hash.clone());
            }
        }
        if let Some(obj) = supplement {
            let stamp = cache::sidecar(obj);
            products.insert(stamp.clone(), hash(&stamp)?);
        }
        products.extend(objects.into_iter().map(|(path, hash)| (path, Some(hash))));
        let warnings = crate::output::diagnostics()
            .into_iter()
            .filter_map(|d| {
                let source = d.source?;
                let file = PathBuf::from(source.file);
                modules
                    .iter()
                    .find(|m| m.file.as_ref() == Some(&file))
                    .map(|m| Warning {
                        project_source: m.project_source,
                        message: d.message,
                        file,
                        span: source.span,
                    })
            })
            .collect();
        let snapshot = Snapshot {
            directories: self.directories(paths, &modules),
            stamps: BTreeMap::new(),
            entry: self.entry.clone(),
            output: self.output.clone(),
            triplet: self.triplet.clone(),
            notices: report.warnings.clone(),
            config: self.config.clone(),
            modules,
            products,
            link: link.to_owned(),
            objects: checks,
            declarations,
            warnings,
        };
        Ok(Prepared {
            deps: self,
            snapshot,
            retained,
        })
    }
}

pub(super) struct Prepared {
    deps: Dependencies,
    snapshot: Snapshot,
    retained: std::collections::HashSet<PathBuf>,
}

impl Prepared {
    // Link outputs can change during preparation. Read their records and sample
    // all new timestamps only after linking and artifact publication succeed.
    pub fn commit(self, outputs: &[PathBuf]) -> Result<(), String> {
        let mut timer = mlc_builder::timing::Timer::new("commit");
        let mut io = measurements::Measurements::new(timer.enabled());
        let Self {
            deps,
            mut snapshot,
            retained,
        } = self;
        for path in outputs {
            let sidecar = cache::sidecar(path);
            let record = io
                .read
                .measure(&sidecar, || fs::read_to_string(&sidecar))
                .map_err(|e| format!("{}: {e}", sidecar.display()))?;
            let (key, digest) = record
                .trim_end()
                .split_once('\n')
                .ok_or("Invalid link cache record")?;
            if key != snapshot.link {
                return Err("Link cache changed during build".into());
            }
            snapshot
                .products
                .insert(path.clone(), Some(digest.to_owned()));
            snapshot
                .products
                .insert(sidecar, Some(content_hash(record.as_bytes())));
        }
        timer.mark("sidecars");
        for (path, dir) in &mut snapshot.directories {
            dir.modified = io
                .directories
                .measure(path, || validation::modified(path))?;
        }
        timer.mark("directories");
        let mut stamps = BTreeMap::new();
        for (file, expected) in snapshot.files() {
            if retained.contains(file) {
                if let Some(stamp) = deps.verified.get(file) {
                    stamps.insert(file.to_owned(), stamp.clone());
                }
                continue;
            }
            match (io.metadata.measure(file, || Stamp::read(file))?, expected) {
                (None, None) => (),
                (Some(stamp), Some(digest)) => {
                    // Never pair a pre-edit hash with a timestamp observed after an edit.
                    if stamp.modified >= deps.started && io.hash(file)?.as_deref() != Some(digest) {
                        return Err(format!("{} changed during build", file.display()));
                    }
                    stamps.insert(file.to_owned(), stamp);
                }
                _ => return Err(format!("{} changed during build", file.display())),
            }
        }
        snapshot.stamps = stamps;
        timer.mark("files");
        let result = deps.update(|index| {
            index.targets.insert(deps.target.clone(), snapshot);
        });
        timer.mark("update");
        io.report();
        result
    }
}

pub(super) struct Pending(Vec<Module>);
