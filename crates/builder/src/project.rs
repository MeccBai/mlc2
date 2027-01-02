//! Project configuration is independent of command-line parsing.
pub use mlc_securer::SafeConfig;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TargetKind {
    Bin,
    #[serde(alias = "lib")]
    Static,
    Shared,
    Driver,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BuildMode {
    #[default]
    Default,
    Debug,
    Release,
    #[serde(rename = "rel-with-info", alias = "relwithdebinfo")]
    RelWithInfo,
}

impl BuildMode {
    pub const fn directory(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Debug => "debug",
            Self::Release => "release",
            Self::RelWithInfo => "rel-with-info",
        }
    }
    pub const fn optimized(self) -> bool {
        matches!(self, Self::Release | Self::RelWithInfo)
    }
    pub const fn debug_info(self) -> bool {
        matches!(self, Self::Debug | Self::RelWithInfo)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct ProjectFile {
    #[serde(default, rename = "CTFE")]
    pub ctfe: CtfeConfig,
    #[serde(default, deserialize_with = "deserialize_safe")]
    pub safe: SafeProfiles,
    pub project: Project,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase", deny_unknown_fields)]
pub struct SafeProfiles {
    #[serde(flatten)]
    common: SafeConfig,
    #[serde(skip_serializing_if = "Option::is_none")]
    debug: Option<SafeOverrides>,
    #[serde(skip_serializing_if = "Option::is_none")]
    release: Option<SafeOverrides>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
struct SafeOverrides {
    divide: Option<bool>,
    array_bounds: Option<bool>,
}

fn deserialize_safe<'de, D: serde::Deserializer<'de>>(d: D) -> Result<SafeProfiles, D::Error> {
    SafeProfiles::deserialize(d).map_err(|e| serde::de::Error::custom(format!("[Safe] {e}")))
}

impl SafeProfiles {
    pub fn for_mode(self, mode: BuildMode) -> SafeConfig {
        let overrides = if mode.optimized() {
            self.release
        } else {
            self.debug
        };
        let Some(profile) = overrides else {
            return self.common;
        };
        let base = self.common;
        SafeConfig {
            divide: profile.divide.unwrap_or(base.divide),
            array_bounds: profile.array_bounds.unwrap_or(base.array_bounds),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct Project {
    /// Seconds between background language-server checks. Zero disables the timer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_interval: Option<u32>,
    #[serde(default)]
    pub mode: Option<BuildMode>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub embedded: bool,
    pub startup: Option<PathBuf>,
    pub board: Option<PathBuf>,
    pub linker_script: Option<PathBuf>,
    pub cpu: Option<String>,
    #[serde(default)]
    pub lib_dirs: Option<Vec<PathBuf>>,
    #[serde(default)]
    pub lib_cache_dir: Option<PathBuf>,
    #[serde(default)]
    pub triplet: Option<String>,
    pub name: String,
    pub version: String,
    #[serde(default = "default_output")]
    pub output_dir: PathBuf,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub packages: Vec<ProjectPackage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<Target>,
}

fn default_output() -> PathBuf {
    "build".into()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct ProjectPackage {
    pub name: String,
    pub source: Option<PathBuf>,
    #[serde(default)]
    pub targets: Vec<String>,
    #[serde(default = "all_modules")]
    pub public: Vec<String>,
    #[serde(default)]
    pub requires: Vec<crate::packages::Requirement>,
}

fn all_modules() -> Vec<String> {
    vec!["*".into()]
}

impl Project {
    fn validate_packages(&self) -> Result<(), String> {
        use std::collections::HashSet;
        let mut names = HashSet::new();
        for package in &self.packages {
            crate::packages::component(&package.name)?;
            if !names.insert(package.name.to_ascii_lowercase()) {
                return Err(format!("Duplicate package: {}", package.name));
            }
            if package.source.is_none() && package.targets.is_empty() {
                return Err(format!(
                    "Package {} requires Source or Targets",
                    package.name
                ));
            }
            if package.source.as_deref().is_some_and(path_is_empty) {
                return Err(format!("Package {} has an empty Source", package.name));
            }
            let mut selected = HashSet::new();
            for name in &package.targets {
                crate::packages::component(name)?;
                if !selected.insert(name.to_ascii_lowercase()) {
                    return Err(format!(
                        "Duplicate target {name} in package {}",
                        package.name
                    ));
                }
                let mut matches = self.targets.iter().filter(|t| t.name == *name);
                let Some(target) = matches.next() else {
                    return Err(format!("Unknown target {name} in package {}", package.name));
                };
                if matches.next().is_some() {
                    return Err(format!("Duplicate project target name: {name}"));
                }
                match target.kind {
                    TargetKind::Bin => {
                        return Err(format!(
                            "Package {} cannot contain executable target {name}",
                            package.name
                        ));
                    }
                    TargetKind::Driver
                        if name != &package.name
                            || package.source.is_some()
                            || package.targets.len() != 1 =>
                    {
                        return Err(format!(
                            "Driver {name} requires a standalone package of the same name"
                        ));
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "PascalCase", deny_unknown_fields)]
pub struct CheckConfig {
    pub deprecated: bool,
    pub unstable: bool,
}

impl CheckConfig {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl Default for CheckConfig {
    fn default() -> Self {
        Self {
            deprecated: true,
            unstable: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct Target {
    #[serde(default, skip_serializing_if = "CheckConfig::is_default")]
    pub check_config: CheckConfig,
    #[serde(default)]
    pub strict: bool,
    #[serde(default)]
    pub requires: Vec<crate::packages::Requirement>,
    #[serde(default)]
    pub mode: Option<BuildMode>,
    #[serde(default)]
    pub lib_dirs: Option<Vec<PathBuf>>,
    #[serde(default)]
    pub lib_cache_dir: Option<PathBuf>,
    #[serde(default)]
    pub triplet: Option<String>,
    pub name: String,
    #[serde(default, skip_serializing_if = "path_is_empty")]
    pub entry: PathBuf,
    #[serde(rename = "Type")]
    pub kind: TargetKind,
    #[serde(default, rename = "Profile")]
    pub profile: Option<BuildMode>,
}

fn path_is_empty(path: &std::path::Path) -> bool {
    path.as_os_str().is_empty()
}

impl Target {
    pub fn source_path(&self, root: &std::path::Path) -> PathBuf {
        if self.entry.as_os_str().is_empty()
            && self.kind != TargetKind::Bin
            && root.join("src").is_dir()
        {
            root.join("src")
        } else {
            root.join(&self.entry)
        }
    }
}

impl ProjectFile {
    pub fn load(root: &std::path::Path) -> Result<Option<Self>, mlc_diagnostic::Report> {
        for name in ["Project.toml", "project.toml"] {
            let path = root.join(name);
            match std::fs::read_to_string(&path) {
                Ok(text) => {
                    return toml::from_str(&text)
                        .and_then(|project: Self| {
                            for target in &project.project.targets {
                                if target.kind == TargetKind::Driver {
                                    if path_is_empty(&target.entry) {
                                        return Err(serde::de::Error::custom(format!(
                                            "Driver target {} requires Entry",
                                            target.name
                                        )));
                                    }
                                    if project.project.embedded {
                                        return Err(serde::de::Error::custom(
                                            "Embedded firmware targets require Type = \"bin\"",
                                        ));
                                    }
                                    continue;
                                }
                                match (target.kind == TargetKind::Bin, path_is_empty(&target.entry))
                                {
                                    (true, true) => {
                                        return Err(serde::de::Error::custom(format!(
                                            "Binary target {} requires Entry",
                                            target.name
                                        )));
                                    }
                                    (false, false) => {
                                        return Err(serde::de::Error::custom(format!(
                                            "Library target {} does not accept Entry",
                                            target.name
                                        )));
                                    }
                                    _ => (),
                                }
                            }
                            project
                                .project
                                .validate_packages()
                                .map_err(serde::de::Error::custom)?;
                            Ok(Some(project))
                        })
                        .map_err(|e: toml::de::Error| {
                            mlc_diagnostic::Report::new(vec![
                                mlc_diagnostic::Diagnostic::error(e.message()).at(
                                    path.to_string_lossy(),
                                    std::sync::Arc::<str>::from(text.as_str()),
                                    e.span().unwrap_or(0..0),
                                ),
                            ])
                        });
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(e) => return Err(format!("{}: {e}", path.display()).into()),
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_packages_need_no_build_target() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Project.toml");
        let header = "[Project]\nName='demo'\nVersion='1.0.0'\n[[Project.Packages]]\nName='kit'\n";
        std::fs::write(&file, format!("{header}Source='src'")).unwrap();
        let project = ProjectFile::load(dir.path()).unwrap().unwrap().project;
        assert!(project.targets.is_empty());
        assert_eq!(project.packages[0].public, ["*"]);
        for (config, expected) in [
            ("", "requires Source or Targets"),
            ("Targets=['missing']", "Unknown target"),
            (
                "Source='src'\n[[Project.Packages]]\nName='kit'\nSource='other'",
                "Duplicate package",
            ),
            (
                "Targets=['app']\n[[Project.Targets]]\nName='app'\nType='bin'\nEntry='app.mml'",
                "executable target",
            ),
            (
                "Targets=['a','a']\n[[Project.Targets]]\nName='a'\nType='static'",
                "Duplicate target",
            ),
        ] {
            std::fs::write(&file, format!("{header}{config}")).unwrap();
            let report = ProjectFile::load(dir.path()).unwrap_err();
            assert!(
                report.diagnostics[0].message.contains(expected),
                "{report:?}"
            );
        }
    }

    #[test]
    fn project_accepts_target_kinds_and_lib_alias() {
        for (kind, expected) in [
            ("bin", TargetKind::Bin),
            ("static", TargetKind::Static),
            ("lib", TargetKind::Static),
            ("shared", TargetKind::Shared),
        ] {
            let text = format!(
                "[Project]\nName='demo'\nVersion='1.0.0'\nOutputDir='build'\n\
                 [[Project.Targets]]\nName='main'\nEntry='main.mml'\nType='{kind}'"
            );
            let project: ProjectFile = toml::from_str(&text).unwrap();
            assert_eq!(project.project.targets[0].kind, expected);
            assert!(toml::from_str::<ProjectFile>(&text.replace(kind, "unknown")).is_err());
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct CtfeConfig {
    #[serde(default = "default_ctfe_time", with = "ctfe_seconds")]
    pub max_time: std::time::Duration,
}
fn default_ctfe_time() -> std::time::Duration {
    std::time::Duration::from_secs(3)
}
impl Default for CtfeConfig {
    fn default() -> Self {
        Self {
            max_time: default_ctfe_time(),
        }
    }
}
mod ctfe_seconds {
    use serde::{Deserialize, Deserializer, Serializer};
    pub fn serialize<S: Serializer>(
        value: &std::time::Duration,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_f64(value.as_secs_f64())
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<std::time::Duration, D::Error> {
        let seconds = f64::deserialize(deserializer)?;
        if !seconds.is_finite() || seconds <= 0.0 {
            return Err(serde::de::Error::custom(
                "CTFE.MaxTime must be a finite positive number of seconds",
            ));
        }
        let duration =
            std::time::Duration::try_from_secs_f64(seconds).map_err(serde::de::Error::custom)?;
        if duration.is_zero() {
            return Err(serde::de::Error::custom(
                "CTFE.MaxTime is below timer resolution",
            ));
        }
        Ok(duration)
    }
}
