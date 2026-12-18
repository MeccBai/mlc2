//! Portable declarations and template artifacts; never persist arena indices.
mod binary;
pub mod cache;
mod hashes;
mod storage;
pub(crate) use storage::{publish_ctfe, refresh_ctfe};
mod summary;
mod symbols;
#[cfg(test)]
mod tests;
mod using;
pub use binary::{from_binary, to_binary};
pub use hashes::{content_hash, semantic_hash};
use mlc_syntax::{ImportModule, parser::out::TempModule};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
pub use storage::{Artifact, ArtifactPaths, convert_c_header, convert_toml, load, publish};
pub use summary::InterfaceSummary;
pub use symbols::Symbols;
/// Resolved type and optional evaluated constant fingerprint, keyed by exported name.
pub type GlobalSignatures = BTreeMap<String, (String, Option<String>)>;
pub type Purity = BTreeMap<String, bool>;
/// Zero-based parameter positions including self. Absence means unknown.
pub type ReturnSources = BTreeMap<String, Vec<mlc_core::ast::linear::ReturnSource>>;
mod templates;
pub use templates::GenericBundle;

/// Existing metadata/header field name; compatibility is governed only by the
/// compiler build number, not an independently maintained format version.
pub const FORMAT_VERSION: u32 = mlc_manifest::BUILD_NUMBER;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ObjectMode {
    Source,
    #[default]
    None,
    Only,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct DependencyHash {
    pub symbols_hash: String,
    pub generic_hash: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Metadata {
    #[serde(default = "format_version")]
    pub format_version: u32,
    pub source_file: String,
    pub module_name: String,
    pub file_hash: String,
    pub symbols_hash: String,
    pub generic_hash: String,
    pub build_key: String,
    pub target: String,
    pub object: ObjectMode,
    pub object_file: Option<String>,
    pub object_hash: Option<String>,
    pub generic: Option<String>,
    pub generic_file_hash: Option<String>,
    pub ctfe_hash: Option<String>,
    pub global_init: Option<String>,
    pub dependencies: BTreeMap<String, DependencyHash>,
}

fn format_version() -> u32 {
    FORMAT_VERSION
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Manifest {
    pub config: Metadata,
    pub symbols: Symbols,
    #[serde(default)]
    pub requires: Vec<ImportModule>,
}

// Exported globals are tracked by resolved signatures. Their raw initializers
// are still protected by the bundle's file hash, not its dependency hash.
pub(crate) fn template_hash(
    module: &TempModule,
    table: &mlc_core::ast::symbols::UsingTable,
) -> Result<String, String> {
    use mlc_syntax::parser::out::TempGlobalStmt;
    let items = module
        .iter()
        .filter(|(item, _)| !matches!(item, TempGlobalStmt::Variable(v) if v.exported))
        .collect::<Vec<_>>();
    using::template_hash(&items, table)
}

impl Manifest {
    pub fn computed_symbols_hash(&self) -> Result<String, String> {
        let (public, external) = self.symbols.public_surface()?;
        let reexports = self
            .requires
            .iter()
            .filter(|import| import.exported())
            .map(ImportModule::path)
            .collect::<std::collections::BTreeSet<_>>();
        let forwards = !reexports.is_empty() || external || !self.config.generic_hash.is_empty();
        semantic_hash(&(
            public,
            reexports,
            &self.config.global_init,
            forwards.then_some(&self.config.dependencies),
        ))
    }

    pub fn source_interface(
        module: &TempModule,
        usings: &mlc_core::ast::symbols::UsingTable,
        dependencies: BTreeMap<String, DependencyHash>,
        global_init: Option<String>,
    ) -> Result<Self, String> {
        Self::source_artifacts(
            module,
            usings,
            dependencies,
            global_init,
            String::new(),
            String::new(),
        )
        .map(|(manifest, _)| manifest)
    }

    /// Hash exactly the template payload that the worker will publish.
    pub(crate) fn source_artifacts(
        module: &TempModule,
        usings: &mlc_core::ast::symbols::UsingTable,
        dependencies: BTreeMap<String, DependencyHash>,
        global_init: Option<String>,
        source_file: String,
        module_name: String,
    ) -> Result<(Self, Option<GenericBundle>), String> {
        let symbols = Symbols::from_module(module);
        let templates = GenericBundle::collect(module, source_file.clone(), module_name.clone());
        let generic_hash = templates
            .as_ref()
            .map(|bundle| template_hash(&bundle.restore(&symbols)?, usings))
            .transpose()?
            .unwrap_or_default();
        let mut manifest = Self {
            symbols,
            requires: module
                .iter()
                .filter_map(|(item, _)| match item {
                    mlc_syntax::parser::out::TempGlobalStmt::Import(import) => Some(import.clone()),
                    _ => None,
                })
                .collect(),
            config: Metadata {
                format_version: FORMAT_VERSION,
                object: ObjectMode::Source,
                source_file,
                module_name,
                generic_hash,
                global_init,
                dependencies,
                ..Default::default()
            },
        };
        manifest.symbols.summary.using_table = usings.clone();
        manifest.config.symbols_hash = manifest.computed_symbols_hash()?;
        Ok((manifest, templates))
    }

    pub fn dependency_hash(&self) -> Result<DependencyHash, String> {
        Ok(DependencyHash {
            // Source manifests are verified at load and sealed by source_interface.
            symbols_hash: match self.config.object {
                ObjectMode::Source => self.config.symbols_hash.clone(),
                ObjectMode::Only | ObjectMode::None => self.computed_symbols_hash()?,
            },
            generic_hash: if self.config.object == ObjectMode::None {
                String::new()
            } else {
                self.config.generic_hash.clone()
            },
        })
    }
}
