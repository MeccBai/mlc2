mod bindings;
mod metrics;
mod prefetch;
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

#[derive(Clone, Copy)]
pub(super) struct SyntaxCache<'a> {
    pub root: &'a Path,
    pub batch: Option<&'a crate::publication::Batch>,
}

struct Scanner<'a> {
    editor: Option<&'a HashMap<PathBuf, &'a str>>,
    metrics: metrics::Metrics,
    resolved: Option<&'a ResolvedImports>,
    cache: Option<SyntaxCache<'a>>,
    paths: Option<&'a PathResolver>,
    resolver: &'a ImportResolver,
    project: PathBuf,
    roots: Option<crate::paths::DiscoveryPaths<'a>>,
    bindings: bindings::Bindings,
    library_roots: Vec<PathBuf>,
    targets: Vec<Target>,
    loaded: HashMap<PathBuf, Option<Result<Loaded, mlc_diagnostic::Report>>>,
    known: HashMap<PathBuf, (TargetIndex, State)>,
    by_name: HashMap<String, TargetIndex>,
    stack: Vec<PathBuf>,
    order: Vec<TargetIndex>,
}

pub(super) fn discover(
    entry: &Path,
    resolver: &ImportResolver,
    paths: Option<&PathResolver>,
    cache: Option<SyntaxCache<'_>>,
    resolved: Option<&ResolvedImports>,
    editor: Option<&HashMap<PathBuf, &str>>,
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
    let roots = paths.map(PathResolver::discovery_paths);
    let library_roots = roots.as_ref().map_or_else(
        || {
            resolver
                .lib_dirs
                .iter()
                .filter_map(|r| r.canonicalize().ok())
                .collect()
        },
        |roots| roots.library_roots.clone(),
    );
    let mut scan = Scanner {
        editor,
        metrics: metrics::Metrics::default(),
        library_roots,
        roots,
        bindings: bindings::Bindings::default(),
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
        by_name: HashMap::new(),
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
    let mut timing = crate::timing::Timer::new("scan");
    for batch in roots.chunks(width) {
        scan.prefetch(batch);
        timing.mark("prefetch");
        for file in batch {
            scan.visit(file.clone(), None)?;
        }
        timing.mark("visit");
    }
    scan.metrics.report();
    let entry = scan.known[&roots[0]].0;
    let mut plan = BuildPlan {
        check_config: paths.map(|p| p.check_config).unwrap_or_default(),
        strict: paths.is_some_and(|p| p.strict),
        triplet: paths.map(|paths| paths.triplet.clone()),
        entry,
        targets: scan.targets,
        order: scan.order,
    };
    plan.expand_usings()?;
    timing.mark("expand_usings");
    Ok(plan)
}

impl Scanner<'_> {
    fn load(
        &self,
        file: &Path,
        root: bool,
        mut submit: impl FnMut(&Path),
    ) -> Result<Loaded, mlc_diagnostic::Report> {
        let node = self.resolved.and_then(|graph| graph.get(file));
        let mut resolve = |import: &mlc_syntax::ImportModule| {
            self.metrics.resolve.measure(|| {
                if let [name] = import.path()
                    && self.paths.is_some_and(|p| p.is_driver_import(file, name))
                {
                    return None;
                }
                let cached = node.and_then(|node| node.bindings.get(import.path()));
                let edge = self.bindings.resolve(file, import, cached, |binding| {
                    self.resolver
                        .module(self.paths, &self.project, file, import, binding)
                });
                if let Ok(ResolvedModule::File(path, _)) = &edge {
                    submit(path);
                }
                Some(edge)
            })
        };
        let mut early = std::collections::VecDeque::new();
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
                    p.requirement.kind == crate::packages::PackageType::Shared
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
            let text = match self.editor.and_then(|sources| sources.get(file)) {
                Some(&text) => text.to_owned(),
                _ => self
                    .metrics
                    .read
                    .measure(|| fs::read_to_string(file))
                    .map_err(|e| format!("{}: {e}", file.display()))?,
            };
            let (mut module, docs) = parse_stream(
                &self.metrics,
                file,
                &text,
                self.cache,
                self.paths
                    .map_or(crate::paths::HOST_TRIPLET, |p| p.triplet.as_str()),
                |import| {
                    let edge = resolve(&import);
                    early.push_back((import, edge));
                },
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
        let mut edges = Vec::with_capacity(imports.len());
        for import in imports {
            // The filtered AST owns edge order. Cached declarations, attributes
            // and driver-injected imports have no early resolution.
            let edge = if early
                .front()
                .is_some_and(|(candidate, _)| candidate == &import)
            {
                early.pop_front().unwrap().1
            } else {
                resolve(&import)
            };
            let Some(edge) = edge else { continue };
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
        let name = module.name();
        // A source file shadowing a builtin is not the builtin itself.
        if let Some(&id) = self.by_name.get(name)
            && matches!(self.targets[id.0].input, TargetInput::Builtin(_))
        {
            return id;
        }
        let id = TargetIndex(self.targets.len());
        self.by_name.insert(name.into(), id);
        self.targets.push(Target {
            project_source: false,
            artifact_stems: vec![],
            id,
            file: PathBuf::from("<builtin>").join(name.replace("::", "/")),
            module_name: name.into(),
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
        let id = TargetIndex(self.targets.len());
        if self.by_name.insert(module_name.clone(), id).is_some() {
            return Err(format!("Ambiguous module name: {module_name}").into());
        }
        self.known.insert(file.clone(), (id, State::Resolving));
        self.targets.push(Target {
            project_source: matches!(input, TargetInput::Source { .. })
                && (file.starts_with(&self.project)
                    || self
                        .roots
                        .as_ref()
                        .and_then(|roots| roots.project_root.as_ref())
                        .is_some_and(|root| file.starts_with(root)))
                && !self.library_roots.iter().any(|root| file.starts_with(root))
                && !self.paths.is_some_and(|p| p.owner(&file).is_some()),
            artifact_stems: self
                .roots
                .as_ref()
                .map(|paths| {
                    self.metrics
                        .stems
                        .measure(|| paths.artifact_stems(&file, &module_name))
                })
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
        if let Some(name) = self
            .roots
            .as_ref()
            .and_then(|p| p.package_module_name(file))
        {
            return name;
        }
        // Canonical paths also normalize relative library roots and Windows prefixes.
        let library_relative = self
            .library_roots
            .iter()
            .find_map(|root| file.strip_prefix(root).ok().map(Path::to_owned));
        let project_relative = self
            .roots
            .as_ref()
            .and_then(|roots| roots.project_root.as_ref())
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

/// Parse an editor replacement with the same target filtering as discovery.
/// Its caller decides whether the existing import graph can be reused.
pub fn parse_editor_module(
    file: &Path,
    text: &str,
    triplet: &str,
) -> Result<TempModule, mlc_diagnostic::Report> {
    parse_source(file, text, None, triplet).map(|(module, _)| module)
}

fn parse_source(
    file: &Path,
    text: &str,
    cache: Option<&Path>,
    triplet: &str,
) -> Result<(TempModule, mlc_syntax::parser::documentation::DocPool), mlc_diagnostic::Report> {
    parse_stream(
        &metrics::Metrics::default(),
        file,
        text,
        cache.map(|root| SyntaxCache { root, batch: None }),
        triplet,
        |_| {},
    )
}

fn parse_stream(
    metrics: &metrics::Metrics,
    file: &Path,
    text: &str,
    cache: Option<SyntaxCache<'_>>,
    triplet: &str,
    mut submit: impl FnMut(mlc_syntax::ImportModule),
) -> Result<(TempModule, mlc_syntax::parser::documentation::DocPool), mlc_diagnostic::Report> {
    let lookup = metrics.cache_read.start();
    let entry = cache.map(|SyntaxCache { root, batch }| {
        let digest = crate::artifacts::content_hash(format!("{triplet}\0{text}").as_bytes());
        let bucket = u8::from_str_radix(&digest[..2], 16).unwrap();
        (root.join(digest), bucket, batch)
    });
    if let Some((path, _, _)) = &entry
        && let Some(parsed) = crate::artifacts::cache::read(path)?
    {
        metrics.cache_read.record(lookup);
        return Ok(parsed);
    }
    metrics.cache_read.record(lookup);
    let source: std::sync::Arc<str> = text.into();
    let lex = metrics.lex.start();
    let mut nested = std::time::Duration::ZERO;
    let tokens = mlc_syntax::parser::tokenize_imports(text, |import| {
        let start = metrics.lex.start();
        submit(import);
        if let Some(start) = start {
            nested += start.elapsed();
        }
    })
    .map_err(|e| {
        mlc_diagnostic::Report::new(vec![mlc_diagnostic::Diagnostic::error(e.message()).at(
            file.to_string_lossy(),
            source.clone(),
            e.span,
        )])
    })?;
    if let Some(start) = lex {
        metrics.lex.add(start.elapsed() - nested);
    }
    let parse = metrics.parse.start();
    let (module, docs, errors) = mlc_syntax::stack::with_source(file, || {
        let include = |attrs: &[String]| crate::target_filter::matches(triplet, attrs);
        if mlc_instance::parallelism(tokens.tokens.len()) > 1 {
            mlc_syntax::parser::parse_filtered_parallel(&tokens, text.len(), include)
        } else {
            mlc_syntax::parser::parse_filtered(&tokens.tokens, text.len(), include)
        }
    });
    metrics.parse.record(parse);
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

    if let Some((path, bucket, batch)) = entry {
        let publish = metrics.cache_publish.start();
        // Transfer only the encoded snapshot. The driver may mutate the module
        // immediately after this call, without waiting for publication.
        let encoded = crate::artifacts::cache::encode(&(&module, &docs))?;
        let write = move || {
            use mlc_syntax::parser::documentation::DocPool;
            use std::sync::Mutex;
            // Never hold a stripe across Rayon work or queue submission.
            static LOCKS: [Mutex<()>; 256] = [const { Mutex::new(()) }; 256];
            let _publish = LOCKS[bucket as usize].lock().unwrap();
            if crate::artifacts::cache::read::<(TempModule, DocPool)>(&path)?.is_none() {
                encoded.publish(&path)?;
            }
            Ok::<_, String>(())
        };
        match batch {
            Some(batch) => batch.submit(write)?,
            None => write()?,
        }
        metrics.cache_publish.record(publish);
    }
    Ok((module, docs))
}

#[cfg(test)]
#[test]
fn module_name_index_preserves_builtin_identity_and_source_ambiguity() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let entry = root.join("main.mml");
    let roots = ["first", "second"].map(|name| root.join(name));
    for folder in &roots {
        fs::create_dir(folder).unwrap();
        fs::write(folder.join("shared.mml"), "import std::meta;").unwrap();
    }
    let resolver = ImportResolver {
        lib_dirs: roots.into(),
    };
    fs::write(&entry, "import first::shared; import std::meta;").unwrap();
    let plan = BuildPlan::discover(&entry, &resolver).unwrap();
    assert_eq!(plan.order, [2, 1, 0].map(TargetIndex));
    assert_eq!(plan.targets[2].module_name, "std::meta");
    assert_eq!(plan.targets[2].supers, [1, 0].map(TargetIndex));

    fs::write(&entry, "import first::shared; import second::shared;").unwrap();
    let error = BuildPlan::discover(&entry, &resolver).unwrap_err();
    assert!(
        error.diagnostics[0]
            .render()
            .contains("Ambiguous module name: shared")
    );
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
fn parallel_packages_share_one_syntax_entry_and_preserve_docs() {
    let root = tempfile::tempdir().unwrap();
    let variants = (0..256)
        .map(|i| format!("V{i}"))
        .collect::<Vec<_>>()
        .join(",");
    let text: String = (0..20)
        .map(|i| format!("doc {{ summary: \"group {i}\" }} enum E{i} {{ {variants} }}\n"))
        .collect();
    let parse = || {
        let (module, docs) = parse_source(
            Path::new("groups.mml"),
            &text,
            Some(root.path()),
            crate::paths::HOST_TRIPLET,
        )
        .unwrap();
        assert_eq!(module.len(), 20);
        assert!(module.iter().all(|(_, span)| docs.id(*span).is_some()));
        module
    };
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(4)
        .build()
        .unwrap();
    let (left, right) = pool.install(|| rayon::join(parse, parse));
    assert!(left == right && left == parse());
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[cfg(test)]
#[test]
fn pipelined_syntax_cache_replaces_corrupt_entries_and_preserves_docs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let text = r#"doc { summary: "example" } enum E { A, B }"#;
    let triplet = crate::paths::HOST_TRIPLET;
    let path = root.join(crate::artifacts::content_hash(
        format!("{triplet}\0{text}").as_bytes(),
    ));
    fs::write(&path, b"damaged").unwrap();
    let batch = crate::publication::Batch::new().unwrap();
    let (mut module, _) = parse_stream(
        &metrics::Metrics::default(),
        Path::new("groups.mml"),
        text,
        Some(SyntaxCache {
            root,
            batch: Some(&batch),
        }),
        triplet,
        |_| {},
    )
    .unwrap();
    module.clear();
    batch.finish().unwrap();
    let (module, docs) = crate::artifacts::cache::read::<(
        TempModule,
        mlc_syntax::parser::documentation::DocPool,
    )>(&path)
    .unwrap()
    .unwrap();
    assert_eq!(module.len(), 1);
    assert!(docs.id(module[0].1).is_some());
}

#[cfg(test)]
#[test]
fn pipelined_syntax_cache_reports_publication_failure() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("missing");
    let batch = crate::publication::Batch::new().unwrap();
    parse_stream(
        &metrics::Metrics::default(),
        Path::new("groups.mml"),
        "enum E { A, B }",
        Some(SyntaxCache {
            root: &root,
            batch: Some(&batch),
        }),
        crate::paths::HOST_TRIPLET,
        |_| {},
    )
    .unwrap();
    assert!(
        batch
            .finish()
            .unwrap_err()
            .contains(&root.display().to_string())
    );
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
