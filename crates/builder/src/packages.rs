//! Installed package catalogue and target requirements.
mod resolve;
#[cfg(test)]
mod tests;

use crate::project::BuildMode;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PackageType {
    /// The complete package, selected by omitting Type on a dependency.
    #[default]
    Package,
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
    fn is_package(&self) -> bool {
        *self == Self::Package
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct Requirement {
    pub name: String,
    pub version: String,
    #[serde(rename = "Type", skip_serializing_if = "PackageType::is_package")]
    pub kind: PackageType,
}
pub(crate) const TOOLCHAIN: [&str; 3] = ["std", "c_std", "system"];

pub fn default_requirements() -> Vec<Requirement> {
    TOOLCHAIN
        .map(|name| Requirement {
            name: name.into(),
            version: "Latest".into(),
            kind: PackageType::Source,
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
            #[serde(default, rename = "Type")]
            kind: PackageType,
        }
        let raw = Raw::deserialize(d)?;
        component(&raw.name).map_err(serde::de::Error::custom)?;
        if raw.version != "Latest" {
            version(&raw.version).map_err(serde::de::Error::custom)?;
        }
        Ok(Self {
            name: raw.name,
            version: raw.version,
            kind: raw.kind,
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
    #[serde(default)]
    pub targets: Vec<InstalledTarget>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct InstalledTarget {
    pub name: String,
    #[serde(rename = "Type")]
    pub kind: PackageType,
    #[serde(flatten)]
    pub binary: Binary,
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
    /// Binaries live under a named target. Source modules use the package root.
    pub target: Option<String>,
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
    if !semver::Version::parse(value).is_ok_and(|v| v.pre.is_empty() && v.build.is_empty()) {
        Err(format!(
            "Package Version must be an exact major.minor.patch version: {value}"
        ))
    } else {
        Ok(())
    }
}
pub fn relative(root: &Path, path: &Path) -> Result<PathBuf, String> {
    if path.as_os_str().is_empty()
        || path.is_absolute()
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
            if !names.insert((p.name.to_ascii_lowercase(), &p.version)) {
                return Err(format!("Duplicate package {} {}", p.name, p.version));
            }
            if p.source.is_none() && p.debug.is_none() && p.release.is_none() {
                return Err(format!(
                    "Package {} needs Source or at least one target",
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
            let mut target_set = None;
            for v in [&p.debug, &p.release].into_iter().flatten() {
                if v.targets.is_empty() {
                    return Err(format!("Package {} profile has no targets", p.name));
                }
                let mut targets = std::collections::HashMap::new();
                for target in &v.targets {
                    component(&target.name)?;
                    if targets
                        .insert(
                            target.name.to_ascii_lowercase(),
                            (&target.name, target.kind),
                        )
                        .is_some()
                    {
                        return Err(format!(
                            "Duplicate target {} in package {}",
                            target.name, p.name
                        ));
                    }
                    match target.kind {
                        PackageType::Static | PackageType::Shared => {}
                        PackageType::Driver
                            if target.name == p.name
                                && p.source.is_none()
                                && v.targets.len() == 1
                                && p.debug.is_none() => {}
                        PackageType::Driver => {
                            return Err(format!(
                                "Driver target {} must be the only target of the same-name release package {}",
                                target.name, p.name
                            ));
                        }
                        _ => {
                            return Err(format!(
                                "Invalid binary type {:?} for target {}",
                                target.kind, target.name
                            ));
                        }
                    }
                    let binary = &target.binary;
                    if binary.triplet.is_empty() {
                        return Err(format!("Missing triplet for target {}", target.name));
                    }
                    if (target.kind == PackageType::Shared) != binary.runtime.is_some() {
                        return Err(format!(
                            "Only Shared targets require a Runtime: {}",
                            target.name
                        ));
                    }
                    for path in [&binary.library, &binary.symbols]
                        .into_iter()
                        .chain(&binary.runtime)
                    {
                        relative(Path::new(""), path)?;
                    }
                }
                if target_set
                    .as_ref()
                    .is_some_and(|previous| previous != &targets)
                {
                    return Err(format!(
                        "Package {} must publish the same targets in each profile",
                        p.name
                    ));
                }
                target_set = Some(targets);
            }
        }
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
