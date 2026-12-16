use super::paths::ImportSearch;
use super::*;
use crate::paths::PathResolver;
use mlc_core::ast::builtins::BuiltinModule;
use mlc_syntax::{ImportModule, parser::out::TempGlobalStmt};
use std::{collections::HashMap, fs};

#[derive(Clone, Copy, PartialEq)]
enum State {
    Resolving,
    Resolved,
}
struct Scanner<'a> {
    resolved: Option<&'a ResolvedImports>,
    cache: Option<&'a Path>,
    paths: Option<&'a PathResolver>,
    resolver: &'a ImportResolver,
    project: PathBuf,
    targets: Vec<Target>,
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
    let mut scan = Scanner {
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
        known: HashMap::new(),
        stack: vec![],
        order: vec![],
    };
    let entry = if is_library {
        let paths = paths.ok_or("Library directory builds require configured paths")?;
        let (_, name) = paths
            .package_identity
            .as_ref()
            .ok_or("Library has no package name")?;
        let mut roots = crate::packages::module_inputs(&entry, name, &paths.triplet)?
            .into_iter()
            .filter(|(_, file, _)| {
                file.extension()
                    .is_some_and(|ext| ext == mlc_manifest::SOURCE_EXTENSION)
            })
            .map(|(_, file, _)| file);
        let first = roots.next().ok_or_else(|| {
            format!(
                "No source modules for library {name} in {}",
                entry.display()
            )
        })?;
        let first = scan.visit(first.canonicalize().map_err(|e| e.to_string())?, None)?;
        for file in roots {
            scan.visit(file.canonicalize().map_err(|e| e.to_string())?, None)?;
        }
        first
    } else {
        scan.visit(entry, None)?
    };
    Ok(BuildPlan {
        triplet: paths.map(|paths| paths.triplet.clone()),
        entry,
        targets: scan.targets,
        order: scan.order,
    })
}

impl Scanner<'_> {
    fn visit_builtin(&mut self, module: BuiltinModule) -> TargetIndex {
        if let Some(target) = self.targets.iter().find(
            |target| matches!(target.input, TargetInput::Builtin(existing) if existing == module),
        ) {
            return target.id;
        }
        let id = TargetIndex(self.targets.len());
        self.targets.push(Target {
            artifact_stems: vec![],
            id,
            file: PathBuf::from("<builtin>").join(module.name().replace("::", "/")),
            module_name: module.name().into(),
            input: TargetInput::Builtin(module),
            imports: HashMap::new(),
            requires: vec![],
            reexports: vec![],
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
        let (input, imports, declared_name) = if file
            .extension()
            .is_some_and(|ext| ext == mlc_manifest::SYMBOL_EXTENSION)
        {
            let manifest = crate::artifacts::load(&file)?.manifest;
            (
                TargetInput::Declaration(manifest.clone()),
                manifest.requires.clone(),
                Some(manifest.config.module_name),
            )
        } else {
            let text = fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
            let (module, docs) = parse_source(
                &file,
                &text,
                self.cache,
                self.paths
                    .map_or(crate::paths::HOST_TRIPLET, |p| p.triplet.as_str()),
            )?;
            let cached = self
                .resolved
                .and_then(|graph| graph.get(&file))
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
                    lines: mlc_syntax::lexer::LineTable::new(&text),
                    text,
                    module,
                    docs,
                },
                imports,
                None,
            )
        };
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
            supers: vec![],
        });
        self.stack.push(file.clone());
        for import in imports {
            let builtin = BuiltinModule::for_import(import.path());
            let edge = self
                .resolved
                .and_then(|graph| graph.get(&file))
                .and_then(|node| node.bindings.get(import.path()));
            let path = match edge {
                Some(path) => path.clone(),
                None => resolve_dependency(
                    self.paths,
                    self.resolver,
                    &self.project,
                    &file,
                    &import,
                    builtin,
                )?,
            };
            let dependency = match path {
                Some(path) => self.visit(path, builtin)?,
                None => self.visit_builtin(builtin.unwrap()),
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
        let library_relative = self.resolver.source_roots().iter().find_map(|root| {
            let root = root.canonicalize().ok()?;
            file.strip_prefix(root).ok().map(Path::to_owned)
        });
        let project_relative = self
            .paths
            .and_then(|paths| paths.project_root.canonicalize().ok())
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

fn parse_source(
    file: &Path,
    text: &str,
    cache: Option<&Path>,
    triplet: &str,
) -> Result<(TempModule, mlc_syntax::parser::documentation::DocPool), mlc_diagnostic::Report> {
    let path = cache.map(|root| {
        root.join(crate::artifacts::content_hash(
            format!("{triplet}\0{text}").as_bytes(),
        ))
    });
    if let Some(path) = &path {
        if let Some(parsed) = crate::artifacts::cache::read(path)? {
            return Ok(parsed);
        }
    }
    let source: std::sync::Arc<str> = text.into();
    let tokens = mlc_syntax::lexer::tokenize(text).map_err(|e| {
        mlc_diagnostic::Report::new(vec![mlc_diagnostic::Diagnostic::error(e.message()).at(
            file.to_string_lossy(),
            source.clone(),
            e.span,
        )])
    })?;
    let (module, docs, errors) =
        mlc_syntax::parser::parse_filtered(&tokens.tokens, text.len(), |attrs| {
            crate::target_filter::matches(triplet, attrs)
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

    if let Some(path) = &path {
        crate::artifacts::cache::write(path, &(&module, &docs))?;
    }
    Ok((module, docs))
}

pub fn resolve_import(
    paths: &PathResolver,
    project: &Path,
    file: &Path,
    import: &ImportModule,
) -> Result<Option<PathBuf>, String> {
    resolve_dependency(
        Some(paths),
        &paths.imports,
        project,
        file,
        import,
        BuiltinModule::for_import(import.path()),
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
    let cached_declarations = paths
        .map(|paths| paths.cached_declaration_roots(&import.path().join("::")))
        .unwrap_or_default();

    let local = if builtin.is_some()
        && !matches!(builtin, Some(BuiltinModule::Meta | BuiltinModule::Ctfe))
    {
        let roots = paths
            .map(|paths| paths.project_root.as_path())
            .into_iter()
            .chain(std::iter::once(project))
            .chain(resolver.lib_dirs.iter().map(PathBuf::as_path));
        match resolver.resolve_in_roots(import, roots, &[], true)? {
            ImportSearch::Found(path) => Some(path),
            ImportSearch::Missing(_) => None,
        }
    } else {
        None
    };
    let dependency = match local {
        Some(path) => Some(path),
        None => paths
            .map(|paths| paths.package_import(file, import))
            .transpose()?
            .flatten(),
    };
    let dependency = match dependency {
        Some(path) => ImportSearch::Found(path),
        None => {
            let mut roots = Vec::new();
            if builtin.is_none() {
                roots.push(file.parent().ok_or("Importing file has no directory")?);
                roots.extend(resolver.lib_dirs.iter().map(PathBuf::as_path));
            } else if paths.is_some() {
                roots.extend(resolver.lib_dirs.iter().filter_map(|root| root.parent()));
            }
            resolver.resolve_in_roots(import, roots, &cached_declarations, builtin.is_some())?
        }
    };

    match (dependency, builtin) {
        (ImportSearch::Missing(_), Some(_)) => Ok(None),
        (search, _) => search.require(file, import).map(Some),
    }
}
