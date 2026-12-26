use super::paths::ResolvedModule;
use super::*;
use crate::paths::PathResolver;
use mlc_semantic::ast::builtins::BuiltinModule;
use mlc_syntax::parser::out::TempGlobalStmt;
use std::{collections::HashMap, fs};

#[derive(Clone, Copy, PartialEq)]
enum State {
    Resolving,
    Resolved,
}
struct Loaded {
    input: TargetInput,
    declared_name: Option<String>,
    edges: Vec<(mlc_syntax::ImportModule, Result<ResolvedModule, String>)>,
}

struct Scanner<'a> {
    resolved: Option<&'a ResolvedImports>,
    cache: Option<&'a Path>,
    paths: Option<&'a PathResolver>,
    resolver: &'a ImportResolver,
    project: PathBuf,
    project_root: Option<PathBuf>,
    library_roots: Vec<PathBuf>,
    targets: Vec<Target>,
    loaded: HashMap<PathBuf, Option<Result<Loaded, mlc_diagnostic::Report>>>,
    known: HashMap<PathBuf, (TargetIndex, State)>,
    stack: Vec<PathBuf>,
    order: Vec<TargetIndex>,
}

pub(super) fn discover(
    entry: &Path,
    resolver: &ImportResolver,
    paths: Option<&PathResolver>,
    cache: Option<&Path>,
    resolved: Option<&ResolvedImports>,
) -> Result<BuildPlan, mlc_diagnostic::Report> {
    let entry = entry.canonicalize().map_err(|e| {
        format!(
            "Cannot open source: {e}\nExpected path: {}",
            std::path::absolute(entry)
                .unwrap_or_else(|_| entry.to_owned())
                .display()
        )
    })?;
    let is_library = entry.is_dir();
    let roots = if paths.is_some() {
        resolver.source_roots()
    } else {
        resolver.lib_dirs.clone()
    };
    let mut scan = Scanner {
        project_root: paths.and_then(|p| p.project_root.canonicalize().ok()),
        library_roots: roots
            .into_iter()
            .filter_map(|r| r.canonicalize().ok())
            .collect(),
        resolved,
        cache,
        paths,
        resolver,
        project: if is_library {
            entry.clone()
        } else {
            entry.parent().ok_or("Entry has no parent")?.to_owned()
        },
        targets: vec![],
        loaded: HashMap::new(),
        known: HashMap::new(),
        stack: vec![],
        order: vec![],
    };
    let roots = if is_library {
        let paths = paths.ok_or("Library directory builds require configured paths")?;
        let (_, name) = paths
            .package_identity
            .as_ref()
            .ok_or("Library has no package name")?;
        let roots = crate::packages::module_inputs(&entry, name, &paths.triplet)?
            .into_iter()
            .filter(|(_, file, _)| {
                file.extension()
                    .is_some_and(|ext| ext == mlc_manifest::SOURCE_EXTENSION)
            })
            .map(|(_, file, _)| file.canonicalize().map_err(|e| e.to_string()))
            .collect::<Result<Vec<_>, _>>()?;
        if roots.is_empty() {
            return Err(format!(
                "No source modules for library {name} in {}",
                entry.display()
            )
            .into());
        }
        roots
    } else {
        vec![entry]
    };
    // A driver adds implicit imports only when entered as a root. A later
    // library root might already have been reached as a dependency.
    let width = if paths.is_some_and(|p| p.driver) {
        1
    } else {
        roots.len()
    };
    for batch in roots.chunks(width) {
        scan.prefetch(batch);
        for file in batch {
            scan.visit(file.clone(), None)?;
        }
    }
    let entry = scan.known[&roots[0]].0;
    let mut plan = BuildPlan {
        strict: paths.is_some_and(|p| p.strict),
        triplet: paths.map(|paths| paths.triplet.clone()),
        entry,
        targets: scan.targets,
        order: scan.order,
    };
    plan.expand_usings()?;
    Ok(plan)
}

impl Scanner<'_> {
    // Workers only read the scan configuration. The caller owns the frontier
    // and reserves each canonical path once, including diamonds and cycles.
    fn prefetch(&mut self, roots: &[PathBuf]) {
        use rayon::prelude::*;
        let mut pending = Vec::new();
        for file in roots {
            self.enqueue(file, &mut pending);
        }
        let mut root = true;
        while !pending.is_empty() {
            let load = |file: &PathBuf| self.load(file, root);
            let batch: Vec<_> = if rayon::current_thread_index().is_some() {
                pending.par_iter().map(load).collect()
            } else {
                // Standalone clients need not create a global Rayon pool.
                pending.iter().map(load).collect()
            };
            root = false;
            for (file, result) in std::mem::take(&mut pending).into_iter().zip(batch) {
                if let Ok(loaded) = &result {
                    for (_, edge) in &loaded.edges {
                        match edge {
                            Ok(ResolvedModule::File(path, _)) => self.enqueue(path, &mut pending),
                            Ok(ResolvedModule::Builtin(_)) => {}
                            Err(_) => break,
                        }
                    }
                }
                *self.loaded.get_mut(&file).unwrap() = Some(result);
            }
        }
    }

    fn enqueue(&mut self, file: &Path, pending: &mut Vec<PathBuf>) {
        if !self.known.contains_key(file) && !self.loaded.contains_key(file) {
            self.loaded.insert(file.to_owned(), None);
            pending.push(file.to_owned());
        }
    }

    fn load(&self, file: &Path, root: bool) -> Result<Loaded, mlc_diagnostic::Report> {
        let (input, imports, declared_name) = if file
            .extension()
            .is_some_and(|ext| ext == mlc_manifest::SYMBOL_EXTENSION)
        {
            let mut artifact = crate::artifacts::load(file)
                .and_then(|artifact| {
                    let target = &artifact.manifest.config.target;
                    if !target.is_empty()
                        && let Some(paths) = self.paths
                        && target != &paths.triplet
                    {
                        return Err(format!(
                            "declaration target '{target}' does not match '{}'",
                            paths.triplet
                        ));
                    }
                    Ok(artifact)
                })
                .map_err(|error| {
                    if self
                        .paths
                        .is_some_and(|paths| paths.is_package_declaration(file))
                    {
                        format!(
                            "Invalid package declaration: {}: {error}. Run mlc setup.",
                            file.display()
                        )
                    } else {
                        format!("{}: {error}", file.display())
                    }
                })?;
            artifact.shared = self.paths.is_some_and(|paths| {
                paths.packages.iter().any(|p| {
                    p.requirement.linkage() == Some(crate::packages::LinkType::Shared)
                        && p.symbols
                            .canonicalize()
                            .is_ok_and(|root| file.starts_with(root))
                })
            });
            let imports = artifact.manifest.requires.clone();
            let name = artifact.manifest.config.module_name.clone();
            (
                TargetInput::Declaration(Box::new(artifact)),
                imports,
                Some(name),
            )
        } else {
            let text = fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
            let (mut module, docs) = parse_source(
                file,
                &text,
                self.cache,
                self.paths
                    .map_or(crate::paths::HOST_TRIPLET, |p| p.triplet.as_str()),
            )?;
            if self.paths.is_some_and(|p| p.driver)
                && root
                && module
                    .iter()
                    .any(|(i, _)| matches!(i, TempGlobalStmt::Driver(_)))
            {
                let helpers = "import std::base; import std::reflection; import std::collection::vec; import std::mem;";
                for (item, _) in parse_source(file, helpers, None, crate::paths::HOST_TRIPLET)?.0 {
                    if let TempGlobalStmt::Import(dep) = &item
                        && !module.iter().any(
                            |(i, _)| matches!(i,TempGlobalStmt::Import(d) if d.path()==dep.path()),
                        )
                    {
                        module.push((item, (0..0).into()));
                    }
                }
            }
            let cached = self
                .resolved
                .and_then(|graph| graph.get(file))
                .and_then(|node| node.source.as_ref())
                .filter(|source| source.digest == crate::artifacts::content_hash(text.as_bytes()));
            let imports = match cached {
                Some(source) => source.imports.clone(),
                None => module
                    .iter()
                    .filter_map(|(item, _)| match item {
                        TempGlobalStmt::Import(import) => Some(import.clone()),
                        _ => None,
                    })
                    .collect(),
            };
            (
                TargetInput::Source {
                    generated: 0,
                    lines: mlc_syntax::lexer::LineTable::new(&text),
                    text,
                    module,
                    docs,
                },
                imports,
                None,
            )
        };
        let node = self.resolved.and_then(|graph| graph.get(file));
        let mut edges = Vec::with_capacity(imports.len());
        for import in imports {
            if let [name] = import.path()
                && self.paths.is_some_and(|p| p.is_driver_import(name))
            {
                continue;
            }
            let cached = node.and_then(|node| node.bindings.get(import.path()));
            let edge = self
                .resolver
                .module(self.paths, &self.project, file, &import, cached);
            let failed = edge.is_err();
            edges.push((import, edge));
            if failed {
                break;
            }
        }
        Ok(Loaded {
            input,
            declared_name,
            edges,
        })
    }

    fn visit_builtin(&mut self, module: BuiltinModule) -> TargetIndex {
        if let Some(target) = self.targets.iter().find(
            |target| matches!(target.input, TargetInput::Builtin(existing) if existing == module),
        ) {
            return target.id;
        }
        let id = TargetIndex(self.targets.len());
        self.targets.push(Target {
            project_source: false,
            artifact_stems: vec![],
            id,
            file: PathBuf::from("<builtin>").join(module.name().replace("::", "/")),
            module_name: module.name().into(),
            input: TargetInput::Builtin(module),
            imports: HashMap::new(),
            requires: vec![],
            reexports: vec![],
            usings: Default::default(),
            ctfe: None,
            supers: vec![],
        });
        self.order.push(id);
        id
    }

    fn visit(
        &mut self,
        file: PathBuf,
        builtin_shadow: Option<BuiltinModule>,
    ) -> Result<TargetIndex, mlc_diagnostic::Report> {
        if let Some((id, state)) = self.known.get(&file) {
            if *state == State::Resolved {
                return Ok(*id);
            }
            let start = self.stack.iter().position(|p| p == &file).unwrap_or(0);
            let cycle: Vec<_> = self.stack[start..]
                .iter()
                .chain(std::iter::once(&file))
                .map(|p| p.display().to_string())
                .collect();
            return Err(format!("Import cycle: {}", cycle.join(" -> ")).into());
        }
        // Replay source-order DFS for stable file IDs, diagnostics and cycle paths.
        let Loaded {
            input,
            declared_name,
            edges,
        } = self.loaded.remove(&file).unwrap().unwrap()?;
        let module_name = declared_name.unwrap_or_else(|| {
            builtin_shadow
                .map(|module| module.name().into())
                .unwrap_or_else(|| self.module_name(&file))
        });
        if self
            .targets
            .iter()
            .any(|target| target.module_name == module_name)
        {
            return Err(format!("Ambiguous module name: {module_name}").into());
        }
        let id = TargetIndex(self.targets.len());
        self.known.insert(file.clone(), (id, State::Resolving));
        self.targets.push(Target {
            project_source: matches!(input, TargetInput::Source { .. })
                && (file.starts_with(&self.project)
                    || self
                        .project_root
                        .as_ref()
                        .is_some_and(|root| file.starts_with(root)))
                && !self.library_roots.iter().any(|root| file.starts_with(root)),
            artifact_stems: self
                .paths
                .map(|paths| paths.artifact_stems(&file, &module_name))
                .transpose()?
                .unwrap_or_default(),
            id,
            file: file.clone(),
            module_name,
            input,
            imports: HashMap::new(),
            requires: vec![],
            reexports: vec![],
            usings: Default::default(),
            ctfe: None,
            supers: vec![],
        });
        self.stack.push(file.clone());
        for (import, edge) in edges {
            let dependency = match edge? {
                ResolvedModule::File(path, shadow) => self.visit(path, shadow)?,
                ResolvedModule::Builtin(module) => self.visit_builtin(module),
            };
            self.targets[id.0]
                .imports
                .insert(import.path().to_vec(), dependency);
            if import.exported() && !self.targets[id.0].reexports.contains(&dependency) {
                self.targets[id.0].reexports.push(dependency);
            }
            if !self.targets[id.0].requires.contains(&dependency) {
                self.targets[id.0].requires.push(dependency);
                self.targets[dependency.0].supers.push(id);
            }
        }
        self.stack.pop();
        self.known.insert(file, (id, State::Resolved));
        self.order.push(id);
        Ok(id)
    }

    fn module_name(&self, file: &Path) -> String {
        if let Some(name) = self.paths.and_then(|p| p.package_module_name(file)) {
            return name;
        }
        // Canonical paths also normalize relative library roots and Windows prefixes.
        let library_relative = self
            .library_roots
            .iter()
            .find_map(|root| file.strip_prefix(root).ok().map(Path::to_owned));
        let project_relative = self
            .project_root
            .as_ref()
            .and_then(|root| file.strip_prefix(root).ok());
        let relative = library_relative
            .as_deref()
            .or_else(|| file.strip_prefix(&self.project).ok())
            .or(project_relative)
            .unwrap_or(file);
        relative
            .with_extension("")
            .components()
            .filter_map(|part| match part {
                std::path::Component::Normal(v) => Some(v.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("::")
    }
}

impl BuildPlan {
    /// Keep file IDs stable for CTFE requests, but select host declarations before
    /// resolving aliases and expanding macros. Imports are unconditional.
    pub fn select_host_sources(&mut self) -> Result<(), mlc_diagnostic::Report> {
        let host = crate::paths::HOST_TRIPLET;
        self.triplet = Some(host.into());
        for target in &mut self.targets {
            if let TargetInput::Source {
                text,
                module,
                docs,
                generated,
                ..
            } = &mut target.input
                && text.contains('#')
            {
                // Re-select ordinary declarations for the host without losing the
                // frozen target-side expansion or executing any Driver twice.
                let tail = module.split_off(module.len() - *generated);
                (*module, *docs) = parse_source(&target.file, text, None, host)?;
                module.retain(|(item, _)| match item {
                    TempGlobalStmt::Inject(_) => false,
                    TempGlobalStmt::Import(d) => target.imports.contains_key(d.path()),
                    _ => true,
                });
                module.extend(tail);
            }
        }
        self.expand_usings()
    }
}

fn parse_source(
    file: &Path,
    text: &str,
    cache: Option<&Path>,
    triplet: &str,
) -> Result<(TempModule, mlc_syntax::parser::documentation::DocPool), mlc_diagnostic::Report> {
    let entry = cache.map(|root| {
        let digest = crate::artifacts::content_hash(format!("{triplet}\0{text}").as_bytes());
        let bucket = u8::from_str_radix(&digest[..2], 16).unwrap();
        (root.join(digest), bucket)
    });
    // Targets share content-addressed syntax entries. On Windows a second
    // publisher can fail to replace an entry another target has just opened.
    // Stripe cold misses by digest and recheck after the first writer exits.
    let _publish = if let Some((path, bucket)) = &entry {
        if let Some(parsed) = crate::artifacts::cache::read(path)? {
            return Ok(parsed);
        }
        use std::sync::Mutex;
        static LOCKS: [Mutex<()>; 256] = [const { Mutex::new(()) }; 256];
        let guard = LOCKS[*bucket as usize].lock().unwrap();
        if let Some(parsed) = crate::artifacts::cache::read(path)? {
            return Ok(parsed);
        }
        Some(guard)
    } else {
        None
    };
    let source: std::sync::Arc<str> = text.into();
    let tokens = mlc_syntax::lexer::tokenize(text).map_err(|e| {
        mlc_diagnostic::Report::new(vec![mlc_diagnostic::Diagnostic::error(e.message()).at(
            file.to_string_lossy(),
            source.clone(),
            e.span,
        )])
    })?;
    let (module, docs, errors) = mlc_syntax::stack::with_source(file, || {
        mlc_syntax::parser::parse_filtered(&tokens.tokens, text.len(), |attrs| {
            crate::target_filter::matches(triplet, attrs)
        })
    });
    if !errors.is_empty() {
        return Err(mlc_diagnostic::Report::new(
            errors
                .iter()
                .map(|e| {
                    mlc_diagnostic::Diagnostic::error(mlc_syntax::parser::diagnostic::message(e))
                        .at(
                            file.to_string_lossy(),
                            source.clone(),
                            e.span().into_range(),
                        )
                })
                .collect(),
        ));
    }
    let module = module.ok_or("Parser returned no module")?;

    if let Some((path, _)) = &entry {
        crate::artifacts::cache::write(path, &(&module, &docs))?;
    }
    Ok((module, docs))
}

#[cfg(test)]
#[test]
fn parallel_discovery_preserves_depth_first_ids_and_errors() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (file, text) in [
        ("main", "import left; import right;"),
        ("left", "import common;"),
        ("right", "import common;"),
        ("common", "func shared() {}"),
        ("unused", "invalid syntax"),
    ] {
        fs::write(root.join(format!("{file}.mml")), text).unwrap();
    }
    let run = |workers| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .unwrap()
            .install(|| {
                BuildPlan::discover(&root.join("main.mml"), &ImportResolver { lib_dirs: vec![] })
            })
    };
    for workers in [1, 4] {
        let plan = run(workers).unwrap();
        let names: Vec<_> = plan
            .targets
            .iter()
            .map(|t| t.module_name.as_str())
            .collect();
        assert_eq!(names, ["main", "left", "common", "right"]);
        assert_eq!(plan.order, [2, 1, 3, 0].map(TargetIndex));
        assert_eq!(plan.targets[2].supers, [1, 3].map(TargetIndex));
    }
    // A sibling fails to load in an earlier wave. The left-hand cycle still
    // wins, just as it did under depth-first discovery.
    fs::write(root.join("right.mml"), "invalid syntax").unwrap();
    fs::write(root.join("common.mml"), "import left;").unwrap();
    let cycle = |workers| run(workers).unwrap_err().diagnostics[0].render();
    let error = cycle(4);
    assert!(error.contains("Import cycle:"), "{error}");
    assert_eq!(error, cycle(1));
}

#[cfg(test)]
#[test]
fn parallel_targets_share_cold_syntax_entries() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path();
    let start = std::sync::Barrier::new(6);
    std::thread::scope(|scope| {
        for _ in 0..6 {
            scope.spawn(|| {
                start.wait();
                for i in 0..12 {
                    let text = format!("func shared() -> i32 {{ return {i}; }}");
                    let (module, _) = parse_source(
                        Path::new("shared.mml"),
                        &text,
                        Some(cache),
                        "x86_64-pc-windows-msvc",
                    )
                    .unwrap();
                    assert_eq!(module.len(), 1);
                }
            });
        }
    });
    assert_eq!(fs::read_dir(cache).unwrap().count(), 12);
}
