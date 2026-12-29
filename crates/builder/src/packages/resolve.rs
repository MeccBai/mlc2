//! Resolve dependencies once per selected set of package outputs.
use super::*;
use std::collections::HashMap;

impl Registry {
    pub fn resolve(
        &self,
        root: &Path,
        requirements: &[Requirement],
        mode: BuildMode,
        triplet: &str,
    ) -> Result<Vec<Resolved>, String> {
        let mut resolver = Resolver {
            registry: self,
            root,
            mode: profile(mode),
            triplet,
            selected: HashMap::new(),
            stack: Vec::new(),
            result: Vec::new(),
        };
        for req in requirements {
            resolver.visit(req)?;
        }
        Ok(resolver.result)
    }
}

struct Resolver<'a> {
    registry: &'a Registry,
    root: &'a Path,
    mode: BuildMode,
    triplet: &'a str,
    selected: HashMap<&'a str, Selection<'a>>,
    stack: Vec<&'a str>,
    result: Vec<Resolved>,
}

// Compare actual selections so 'Source' and the default agree for source-only
// packages even if reached through different dependency paths.
#[derive(PartialEq, Eq)]
struct Selection<'a> {
    version: &'a str,
    source: bool,
    targets: Vec<&'a InstalledTarget>,
}

impl Resolver<'_> {
    fn visit(&mut self, req: &Requirement) -> Result<(), String> {
        if self.stack.contains(&req.name.as_str()) {
            return Err(format!(
                "Package dependency cycle: {} -> {}",
                self.stack.join(" -> "),
                req.name
            ));
        }
        let mut candidates = self.registry.packages.iter().filter(|p| p.name == req.name);
        let package = if req.version == "Latest" {
            candidates
                .max_by_key(|p| {
                    semver::Version::parse(&p.version).expect("validated package version")
                })
                .ok_or_else(|| format!("No stable version installed for package {}", req.name))?
        } else {
            candidates
                .find(|p| p.version == req.version)
                .ok_or_else(|| {
                    format!(
                        "Package {} {} is not installed\nExpected registry: {}",
                        req.name,
                        req.version,
                        self.root.join("packages/packages.toml").display()
                    )
                })?
        };
        let (mode, triplet) = if req.kind == PackageType::Driver {
            (BuildMode::Release, crate::paths::HOST_TRIPLET)
        } else {
            (self.mode, self.triplet)
        };
        let selection = package.select(req.kind, mode)?;
        if let Some(previous) = self.selected.get(package.name.as_str()) {
            return if previous == &selection {
                Ok(())
            } else {
                Err(format!(
                    "Conflicting requirements for package {}",
                    package.name
                ))
            };
        }
        self.stack.push(&package.name);
        // Driver artifacts are self-contained. Only source consumption executes
        // a package's own build-time drivers.
        if req.kind != PackageType::Driver {
            for dependency in &package.requires {
                if selection.source || dependency.kind != PackageType::Driver {
                    self.visit(dependency)?;
                }
            }
        }
        self.stack.pop();
        let base = self
            .root
            .join("packages")
            .join(&package.name)
            .join(&package.version);
        if selection.source {
            self.result
                .push(package.resolve_source(base.join("source"), mode, triplet)?);
        }
        for target in &selection.targets {
            let dir = base.join(mode.directory()).join(&target.name);
            self.result
                .push(package.resolve_target(target, dir, mode, triplet)?);
        }
        self.selected.insert(&package.name, selection);
        Ok(())
    }
}

impl Package {
    fn select(&self, kind: PackageType, mode: BuildMode) -> Result<Selection<'_>, String> {
        let source =
            self.source.is_some() && matches!(kind, PackageType::Source | PackageType::Package);
        let needs_targets = match kind {
            PackageType::Source => false,
            PackageType::Package => [&self.debug, &self.release]
                .into_iter()
                .flatten()
                .flat_map(|v| &v.targets)
                .any(|t| t.kind != PackageType::Driver),
            _ => true,
        };
        let mut targets = Vec::new();
        if needs_targets {
            let variants = if mode == BuildMode::Release {
                self.release.as_ref()
            } else {
                self.debug.as_ref()
            }
            .ok_or_else(|| {
                format!(
                    "Package {} {} has no {} profile",
                    self.name,
                    self.version,
                    mode.directory()
                )
            })?;
            targets.extend(variants.targets.iter().filter(|t| match kind {
                PackageType::Package => t.kind != PackageType::Driver,
                _ => t.kind == kind,
            }));
        }
        if targets.is_empty() && (needs_targets || !source) {
            if kind == PackageType::Package {
                return Err(format!(
                    "Package {} is a host driver. Specify Type = \"Driver\"",
                    self.name
                ));
            }
            return Err(format!(
                "Package {} has no {kind:?} representation",
                self.name
            ));
        }
        Ok(Selection {
            version: &self.version,
            source,
            targets,
        })
    }

    fn resolved(&self, kind: PackageType, root: PathBuf, profile: BuildMode) -> Resolved {
        Resolved {
            requirement: Requirement {
                name: self.name.clone(),
                version: self.version.clone(),
                kind,
            },
            package: self.clone(),
            target: None,
            symbols: root.clone(),
            root,
            library: None,
            runtime: None,
            profile,
        }
    }

    fn resolve_source(
        &self,
        root: PathBuf,
        mode: BuildMode,
        triplet: &str,
    ) -> Result<Resolved, String> {
        let source = self.source.as_ref().expect("selected package source");
        if source.triplet.as_deref().is_some_and(|t| t != triplet) {
            return Err(format!(
                "Package {} Source is compiled for a different triplet",
                self.name
            ));
        }
        if !root.is_dir() {
            return Err(format!(
                "Package source directory not found\nExpected path: {}",
                root.display()
            ));
        }
        Ok(self.resolved(PackageType::Source, root, mode))
    }

    fn resolve_target(
        &self,
        target: &InstalledTarget,
        root: PathBuf,
        mode: BuildMode,
        triplet: &str,
    ) -> Result<Resolved, String> {
        let binary = &target.binary;
        if binary.triplet != triplet {
            return Err(format!(
                "Package {} binary target {} does not match {triplet}",
                self.name, binary.triplet
            ));
        }
        let library = root.join(&binary.library);
        if !library.is_file() {
            return Err(format!(
                "Package library not found\nExpected path: {}",
                library.display()
            ));
        }
        let symbols = root.join(&binary.symbols);
        if target.kind == PackageType::Driver {
            if !symbols.is_file()
                || symbols != library.with_extension(mlc_manifest::SYMBOL_EXTENSION)
            {
                return Err(format!(
                    "Missing or mismatched Driver contract: {}",
                    symbols.display()
                ));
            }
        } else if !symbols.is_dir() {
            return Err(format!(
                "Package symbols directory not found\nExpected path: {}",
                symbols.display()
            ));
        }
        let runtime = binary.runtime.as_ref().map(|path| root.join(path));
        if let Some(path) = &runtime
            && !path.is_file()
        {
            return Err(format!(
                "Package runtime not found\nExpected path: {}",
                path.display()
            ));
        }
        Ok(Resolved {
            target: Some(target.name.clone()),
            symbols,
            library: Some(library),
            runtime,
            ..self.resolved(target.kind, root, mode)
        })
    }
}
