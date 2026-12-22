//! Installed package catalogue and target requirements.
use crate::project::BuildMode;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PackageType {
    #[serde(alias = "source")]
    Source,
    #[serde(alias = "static")]
    Static,
    #[serde(alias = "shared")]
    Shared,
    #[serde(alias = "driver")]
    Driver,
}
impl PackageType {
    pub fn directory(self) -> &'static str {
        match self {
            Self::Source => "source",
            Self::Static => "static",
            Self::Shared => "shared",
            Self::Driver => "driver",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LinkType {
    #[serde(alias = "static")]
    Static,
    #[serde(alias = "shared", alias = "Dynamic", alias = "dynamic")]
    Shared,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct Requirement {
    pub name: String,
    pub version: String,
    #[serde(rename = "Type")]
    pub kind: PackageType,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link_type: Option<LinkType>,
}
pub(crate) const TOOLCHAIN: [&str; 3] = ["std", "c_std", "system"];

pub fn default_requirements() -> Vec<Requirement> {
    TOOLCHAIN
        .map(|name| Requirement {
            name: name.into(),
            version: "Latest".into(),
            kind: PackageType::Source,
            link_type: None,
        })
        .into()
}

impl<'de> Deserialize<'de> for Requirement {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase", deny_unknown_fields)]
        struct Raw {
            name: String,
            version: String,
            #[serde(rename = "Type")]
            kind: PackageType,
            #[serde(default)]
            link_type: Option<LinkType>,
        }
        let raw = Raw::deserialize(d)?;
        component(&raw.name).map_err(serde::de::Error::custom)?;
        if raw.version != "Latest" {
            version(&raw.version).map_err(serde::de::Error::custom)?;
        }
        if raw.kind != PackageType::Source && raw.link_type.is_some() {
            return Err(serde::de::Error::custom(
                "LinkType is only valid for Type = Source; Static and Shared have fixed linkage",
            ));
        }
        Ok(Self {
            name: raw.name,
            version: raw.version,
            kind: raw.kind,
            link_type: raw.link_type,
        })
    }
}
impl Requirement {
    pub fn linkage(&self) -> Option<LinkType> {
        Some(match self.kind {
            PackageType::Driver => return None,
            PackageType::Static => LinkType::Static,
            PackageType::Shared => LinkType::Shared,
            PackageType::Source => self.link_type.unwrap_or(LinkType::Static),
        })
    }
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct Registry {
    #[serde(default)]
    pub packages: Vec<Package>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct Package {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub public: Vec<String>,
    #[serde(default)]
    pub requires: Vec<Requirement>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub debug: Option<Variants>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<Variants>,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct Variants {
    #[serde(default, rename = "Static", skip_serializing_if = "Option::is_none")]
    pub static_lib: Option<Binary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared: Option<Binary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub driver: Option<Binary>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct Source {
    #[serde(default)]
    pub declaration_only: bool,
    #[serde(default)]
    pub triplet: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct Binary {
    pub library: PathBuf,
    #[serde(default = "symbols_directory")]
    pub symbols: PathBuf,
    #[serde(default)]
    pub runtime: Option<PathBuf>,
    pub triplet: String,
}
fn symbols_directory() -> PathBuf {
    "modules".into()
}
#[derive(Debug, Clone)]
pub struct Resolved {
    pub requirement: Requirement,
    pub package: Package,
    pub root: PathBuf,
    pub symbols: PathBuf,
    pub library: Option<PathBuf>,
    pub runtime: Option<PathBuf>,
    pub profile: BuildMode,
}
pub fn installation(executable: &Path) -> PathBuf {
    std::env::var_os("MLC")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let root = executable.parent().unwrap_or(Path::new("."));
            if root.file_name().is_some_and(|s| s == "bin") {
                return root.parent().unwrap_or(root).to_owned();
            }
            if !root.join("packages/packages.toml").is_file() {
                // Cargo places development binaries under target/<profile>, with
                // an additional target triple directory for cross builds.
                for target in root.ancestors().skip(1).take(2) {
                    if target.file_name().is_some_and(|name| name == "target")
                        && let Some(workspace) = target.parent()
                        && workspace.join("Cargo.toml").is_file()
                        && workspace.join("packages/packages.toml").is_file()
                    {
                        return workspace.to_owned();
                    }
                }
            }
            root.to_owned()
        })
}
pub fn profile(mode: BuildMode) -> BuildMode {
    if mode.optimized() {
        BuildMode::Release
    } else {
        BuildMode::Debug
    }
}
pub fn component(value: &str) -> Result<(), String> {
    if value.is_empty()
        || !value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        Err(format!("Invalid package name: {value}"))
    } else {
        Ok(())
    }
}
pub fn version(value: &str) -> Result<(), String> {
    let parts = value.split('.').collect::<Vec<_>>();
    if parts.len() != 3
        || parts
            .iter()
            .any(|p| p.is_empty() || !p.bytes().all(|c| c.is_ascii_digit()))
    {
        Err(format!(
            "Package Version must be an exact major.minor.patch version: {value}"
        ))
    } else {
        Ok(())
    }
}
pub fn relative(root: &Path, path: &Path) -> Result<PathBuf, String> {
    if path.is_absolute()
        || path
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        return Err(format!(
            "Package path must stay within its representation directory: {}",
            path.display()
        ));
    }
    Ok(root.join(path))
}
impl Registry {
    pub fn load(root: &Path) -> Result<Self, String> {
        let path = root.join("packages/packages.toml");
        match fs::read_to_string(&path) {
            Ok(text) => {
                let registry: Self =
                    toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
                registry.validate()?;
                Ok(registry)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }
    pub fn validate(&self) -> Result<(), String> {
        let mut names = std::collections::HashSet::new();
        for p in &self.packages {
            component(&p.name)?;
            version(&p.version)?;
            if !names.insert((&p.name, &p.version)) {
                return Err(format!("Duplicate package {} {}", p.name, p.version));
            }
            if p.source.is_none() && p.debug.is_none() && p.release.is_none() {
                return Err(format!(
                    "Package {} has no Source, Static or Shared representation",
                    p.name
                ));
            }
            for module in p.public.iter().filter(|module| module.as_str() != "*") {
                if module.split("::").next() != Some(p.name.as_str())
                    || module.split("::").any(|part| {
                        part.is_empty()
                            || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    })
                {
                    return Err(format!(
                        "Invalid public module for package {}: {module}",
                        p.name
                    ));
                }
            }
            for v in [&p.debug, &p.release].into_iter().flatten() {
                if v.static_lib.is_none() && v.shared.is_none() && v.driver.is_none() {
                    return Err(format!(
                        "Package {} profile needs Static, Shared or Driver",
                        p.name
                    ));
                }
            }
        }
        Ok(())
    }
    pub fn resolve(
        &self,
        root: &Path,
        requirements: &[Requirement],
        mode: BuildMode,
        triplet: &str,
    ) -> Result<Vec<Resolved>, String> {
        let mut result = vec![];
        let mut versions = std::collections::HashMap::new();
        let mut stack = vec![];
        for r in requirements {
            self.visit(
                root,
                r,
                profile(mode),
                triplet,
                &mut versions,
                &mut stack,
                &mut result,
            )?;
        }
        Ok(result)
    }
    fn visit(
        &self,
        root: &Path,
        r: &Requirement,
        mode: BuildMode,
        triplet: &str,
        versions: &mut std::collections::HashMap<String, (String, PackageType, Option<LinkType>)>,
        stack: &mut Vec<String>,
        result: &mut Vec<Resolved>,
    ) -> Result<(), String> {
        if stack.contains(&r.name) {
            return Err(format!(
                "Package dependency cycle: {} -> {}",
                stack.join(" -> "),
                r.name
            ));
        }
        let (mode, triplet) = if r.kind == PackageType::Driver {
            (BuildMode::Release, crate::paths::HOST_TRIPLET)
        } else {
            (mode, triplet)
        };
        let mut exact;
        let r = if r.version == "Latest" {
            let latest = self
                .packages
                .iter()
                .filter(|p| p.name == r.name)
                .filter_map(|p| semver::Version::parse(&p.version).ok())
                .filter(|v| v.pre.is_empty())
                .max()
                .ok_or_else(|| format!("No stable version installed for package {}", r.name))?;
            exact = r.clone();
            exact.version = latest.to_string();
            &exact
        } else {
            r
        };
        let identity = (r.version.clone(), r.kind, r.linkage());
        if let Some(previous) = versions.get(&r.name) {
            if previous != &identity {
                return Err(format!("Conflicting requirements for package {}", r.name));
            }
            return Ok(());
        }
        let p = self
            .packages
            .iter()
            .find(|p| p.name == r.name && p.version == r.version)
            .ok_or_else(|| {
                format!(
                    "Package {} {} is not installed\nExpected registry: {}",
                    r.name,
                    r.version,
                    root.join("packages/packages.toml").display()
                )
            })?;
        let base = root.join("packages").join(&r.name).join(&r.version);
        let directory = if r.kind == PackageType::Source {
            base.join("source")
        } else {
            base.join(mode.directory()).join(r.kind.directory())
        };
        let mut resolved = Resolved {
            requirement: r.clone(),
            package: p.clone(),
            root: directory.clone(),
            symbols: directory.clone(),
            library: None,
            runtime: None,
            profile: mode,
        };
        match r.kind {
            PackageType::Source => {
                let source = p
                    .source
                    .as_ref()
                    .ok_or_else(|| format!("Package {} has no Source representation", r.name))?;
                if source.triplet.as_deref().is_some_and(|t| t != triplet) {
                    return Err(format!(
                        "Package {} Source is compiled for a different triplet",
                        r.name
                    ));
                }
                if !directory.is_dir() {
                    return Err(format!(
                        "Package source directory not found\nExpected path: {}",
                        directory.display()
                    ));
                }
            }
            PackageType::Driver | PackageType::Static | PackageType::Shared => {
                let variants = if mode == BuildMode::Release {
                    p.release.as_ref()
                } else {
                    p.debug.as_ref()
                }
                .ok_or_else(|| {
                    format!(
                        "Package {} {} has no {} profile",
                        r.name,
                        r.version,
                        mode.directory()
                    )
                })?;
                let binary = match r.kind {
                    PackageType::Static => variants.static_lib.as_ref(),
                    PackageType::Shared => variants.shared.as_ref(),
                    PackageType::Driver => variants.driver.as_ref(),
                    PackageType::Source => unreachable!(),
                }
                .ok_or_else(|| format!("Package {} has no {:?} representation", r.name, r.kind))?;
                if binary.triplet != triplet {
                    return Err(format!(
                        "Package {} binary target {} does not match {triplet}",
                        r.name, binary.triplet
                    ));
                }
                let library = relative(&directory, &binary.library)?;
                if !library.is_file() {
                    return Err(format!(
                        "Package library not found\nExpected path: {}",
                        library.display()
                    ));
                }
                resolved.symbols = relative(&directory, &binary.symbols)?;
                if r.kind == PackageType::Driver
                    && (!resolved.symbols.is_file()
                        || resolved.symbols
                            != library.with_extension(mlc_manifest::SYMBOL_EXTENSION))
                {
                    return Err(format!(
                        "Missing or mismatched Driver contract: {}",
                        resolved.symbols.display()
                    ));
                }
                resolved.library = Some(library);
                if let Some(runtime) = &binary.runtime {
                    let runtime = relative(&directory, runtime)?;
                    if !runtime.is_file() {
                        return Err(format!(
                            "Package runtime not found\nExpected path: {}",
                            runtime.display()
                        ));
                    }
                    resolved.runtime = Some(runtime);
                }
            }
        }
        versions.insert(r.name.clone(), identity);
        stack.push(r.name.clone());
        // Host drivers are self-contained. A source package binds its own
        // build-time drivers when compiled in its separate package context.
        if r.kind != PackageType::Driver {
            for dependency in &p.requires {
                if dependency.kind != PackageType::Driver {
                    self.visit(root, dependency, mode, triplet, versions, stack, result)?;
                }
            }
        }
        stack.pop();
        result.push(resolved);
        Ok(())
    }
    pub fn save(&self, root: &Path) -> Result<(), String> {
        self.validate()?;
        fs::create_dir_all(root.join("packages")).map_err(|e| e.to_string())?;
        let mut file =
            tempfile::NamedTempFile::new_in(root.join("packages")).map_err(|e| e.to_string())?;
        use std::io::Write;
        file.write_all(
            toml::to_string_pretty(self)
                .map_err(|e| e.to_string())?
                .as_bytes(),
        )
        .map_err(|e| e.to_string())?;
        file.persist(root.join("packages/packages.toml"))
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalogue_lives_inside_packages_and_never_reads_the_old_root_file() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("packages.toml"), "obsolete root catalogue").unwrap();
        assert!(Registry::load(root.path()).unwrap().packages.is_empty());
        Registry::default().save(root.path()).unwrap();
        assert!(root.path().join("packages/packages.toml").is_file());
        assert_eq!(
            fs::read_to_string(root.path().join("packages.toml")).unwrap(),
            "obsolete root catalogue"
        );
    }
    #[test]
    fn latest_uses_numeric_order_and_resolves_to_an_exact_version() {
        let root = tempfile::tempdir().unwrap();
        let mut registry = Registry { packages: vec![] };
        let req: Requirement =
            toml::from_str("Name='lib'\nVersion='Latest'\nType='Source'").unwrap();
        let resolve = |registry: &Registry| {
            registry.resolve(
                root.path(),
                std::slice::from_ref(&req),
                BuildMode::Debug,
                "host",
            )
        };
        assert!(resolve(&registry).is_err());
        for version in ["1.10.0", "1.9.9"] {
            registry.packages.push(
                toml::from_str(&format!("Name='lib'\nVersion='{version}'\n[Source]")).unwrap(),
            );
            fs::create_dir_all(
                root.path()
                    .join("packages/lib")
                    .join(version)
                    .join("source"),
            )
            .unwrap();
        }
        assert_eq!(resolve(&registry).unwrap()[0].requirement.version, "1.10.0");
    }

    #[test]
    fn validates_requirement_linkage() {
        let source: Requirement =
            toml::from_str("Name='demo'\nVersion='1.5.1'\nType='Source'\nLinkType='Shared'")
                .unwrap();
        assert_eq!(source.linkage(), Some(LinkType::Shared));
        for kind in ["Static", "Shared", "Driver"] {
            let error = toml::from_str::<Requirement>(&format!(
                "Name='demo'\nVersion='1.5.1'\nType='{kind}'\nLinkType='Shared'"
            ))
            .unwrap_err();
            assert!(error.to_string().contains("only valid"));
        }
        assert!(version("1.0").is_err());
        assert!(component("../escape").is_err());
        assert!(relative(Path::new("root"), Path::new("../outside")).is_err());
    }
    #[test]
    fn rejects_empty_profiles_and_dependency_cycles() {
        let mut registry: Registry =
            toml::from_str("[[Packages]]\nName='a'\nVersion='1.0.0'\n[Packages.Debug]").unwrap();
        assert!(registry.validate().is_err());
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("packages/a/1.0.0/source");
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("main.mml"), "").unwrap();
        let requirement = Requirement {
            name: "a".into(),
            version: "1.0.0".into(),
            kind: PackageType::Source,
            link_type: None,
        };
        registry.packages[0].debug = None;
        registry.packages[0].source = Some(Source {
            triplet: None,
            declaration_only: false,
        });
        registry.packages[0].requires.push(requirement.clone());
        assert!(
            registry
                .resolve(
                    root.path(),
                    &[requirement],
                    BuildMode::Default,
                    "x86_64-pc-windows-msvc"
                )
                .unwrap_err()
                .contains("cycle")
        );
    }
}

pub(crate) fn module_path(relative: &Path) -> String {
    relative
        .with_extension("")
        .iter()
        .map(|part| part.to_string_lossy())
        .collect::<Vec<_>>()
        .join("::")
}

pub fn is_public(public: &[String], module: &str) -> bool {
    public.iter().any(|name| name == "*" || name == module)
}

/// Source-package inputs, with target-specific files overriding portable ones.
pub fn source_inputs(
    package: &Resolved,
    triplet: &str,
) -> Result<Vec<(String, PathBuf, bool)>, String> {
    module_inputs(&package.root, &package.requirement.name, triplet)
}

pub fn module_inputs(
    root: &Path,
    name: &str,
    triplet: &str,
) -> Result<Vec<(String, PathBuf, bool)>, String> {
    fn visit(root: &Path, current: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
        for entry in fs::read_dir(current).map_err(|e| format!("{}: {e}", current.display()))? {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = entry.path();
            if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
                if entry.file_name() != "targets"
                    && !entry.file_name().to_string_lossy().starts_with('.')
                {
                    visit(root, &path, files)?;
                }
            } else if path.extension().is_some_and(|e| {
                e == mlc_manifest::SOURCE_EXTENSION
                    || e == mlc_manifest::C_HEADER_EXTENSION
                    || e == mlc_manifest::TOML_EXTENSION
            }) {
                files.push(path.strip_prefix(root).unwrap().to_owned());
            }
        }
        Ok(())
    }
    let mut result = std::collections::BTreeMap::new();
    for (root, targeted) in [
        (root.to_owned(), false),
        (root.join("targets").join(triplet), true),
    ] {
        if (targeted && triplet.is_empty()) || !root.is_dir() {
            continue;
        }
        let mut files = vec![];
        visit(&root, &root, &mut files)?;
        for relative in files {
            let file = root.join(&relative);
            let module = module_path(&relative);
            if module.split("::").next() != Some(name) {
                continue;
            }
            result.insert(module, (file, targeted));
        }
    }
    Ok(result
        .into_iter()
        .map(|(module, (path, targeted))| (module, path, targeted))
        .collect())
}
pub fn prepare_declarations(
    package: &Resolved,
    triplet: &str,
) -> Result<usize, mlc_diagnostic::Report> {
    prepare_declarations_in(&package.root, &package.requirement.name, triplet)
}

pub fn prepare_declarations_in(
    root: &Path,
    name: &str,
    triplet: &str,
) -> Result<usize, mlc_diagnostic::Report> {
    let mut count = 0;
    for (module, input, targeted) in module_inputs(root, name, triplet)? {
        let extension = input.extension().unwrap();
        if extension == mlc_manifest::SOURCE_EXTENSION {
            continue;
        }
        let output = root
            .join(".compiled/declarations")
            .join(triplet)
            .join(module.split("::").collect::<PathBuf>())
            .with_extension(mlc_manifest::SYMBOL_EXTENSION);
        if extension == mlc_manifest::C_HEADER_EXTENSION {
            crate::artifacts::convert_c_header(
                &input,
                &output,
                &module,
                if targeted { triplet } else { "universal" },
            )?;
        } else {
            crate::artifacts::convert_toml(&input, &output)?;
        }
        count += 1;
    }
    Ok(count)
}
