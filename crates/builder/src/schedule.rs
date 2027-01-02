//! Dependency-driven execution and incremental build decisions.
mod batch;
mod directories;
pub mod documentation;
mod executor;
mod storage;
#[cfg(test)]
mod tests;
mod worker;
use crate::{
    artifacts::{Artifact, content_hash},
    plan::{BuildPlan, Target, TargetIndex},
    publication as io,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuildOptions {
    #[serde(default)]
    pub module_options: std::collections::HashMap<String, ModuleOptions>,
    #[serde(default)]
    pub mode: crate::project::BuildMode,
    pub output: PathBuf,
    pub target: String,
    pub compiler_id: String,
    pub compiler_options: Vec<String>,
    /// Per-file lowering fingerprints, never included in other files' cache keys.
    #[serde(default)]
    pub module_fingerprints: std::collections::HashMap<String, String>,
    pub workers: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModuleOptions {
    pub mode: crate::project::BuildMode,
    pub compiler_options: Vec<String>,
}

/// Immutable metadata available before any object is emitted or published.
#[derive(Debug)]
pub struct Dependency {
    pub module_name: String,
    pub hash: crate::artifacts::DependencyHash,
}

#[derive(Debug)]
enum Nextable {
    Module(Dependency),
    Builtin,
    Failed,
}

pub struct CompileRequest<'a> {
    pub target: &'a Target,
    pub dependencies: &'a [&'a Dependency],
    pub options: &'a BuildOptions,
}

/// Compilation belongs to the caller: no Rc AST/package crosses worker boundaries.
/// Returning no IR explicitly creates a declarations-only artifact.
pub struct CompileOutput {
    pub summary: crate::artifacts::InterfaceSummary,
    pub ir: Option<String>,
    pub global_init: Option<String>,
}

#[derive(Debug, Clone)]
pub enum NodeResult {
    Built(Artifact),
    Cached(Artifact),
    Declaration(Artifact),
    Builtin,
    Failed {
        file: PathBuf,
        error: String,
    },
    Blocked {
        file: PathBuf,
        dependencies: Vec<TargetIndex>,
    },
}
impl NodeResult {
    fn succeeded(&self) -> bool {
        !matches!(self, Self::Failed { .. } | Self::Blocked { .. })
    }

    pub fn artifact(&self) -> Option<&Artifact> {
        match self {
            Self::Built(a) | Self::Cached(a) | Self::Declaration(a) => Some(a),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub struct BuildReport {
    pub warnings: Vec<String>,
    pub results: Vec<NodeResult>,
    pub objects: Vec<PathBuf>,
    /// Compare with the previous linked output's key, including object contents.
    pub link_key: String,
}
impl BuildReport {
    pub fn succeeded(&self) -> bool {
        self.results.iter().all(NodeResult::succeeded)
    }
}

/// One task graph run per build. Only ready nodes are executed; no worker waits
/// for an unfinished predecessor, and Result failure is handled by this layer.
pub fn build(
    plan: BuildPlan,
    options: BuildOptions,
    compile: impl Fn(CompileRequest<'_>) -> Result<CompileOutput, String> + Sync,
) -> Result<BuildReport, String> {
    build_with_progress(plan, options, compile, |_, _| {})
}

/// Reports each completed node, including cache hits, declarations and failures.
/// The observer may run concurrently; it does not participate in cache decisions.
pub fn build_with_progress(
    plan: BuildPlan,
    options: BuildOptions,
    compile: impl Fn(CompileRequest<'_>) -> Result<CompileOutput, String> + Sync,
    completed: impl Fn(&Target, &NodeResult) + Sync,
) -> Result<BuildReport, String> {
    build_grouped(plan, Vec::new(), options, compile, completed)
}

pub fn build_grouped(
    plan: BuildPlan,
    groups: Vec<Vec<usize>>,
    options: BuildOptions,
    compile: impl Fn(CompileRequest<'_>) -> Result<CompileOutput, String> + Sync,
    completed: impl Fn(&Target, &NodeResult) + Sync,
) -> Result<BuildReport, String> {
    if options.workers == 0 {
        return Err("Build requires at least one worker".into());
    }
    let io = io::configured()?;
    validate(&plan)?;
    if plan
        .triplet
        .as_ref()
        .is_some_and(|triplet| triplet != &options.target)
    {
        return Err("Build target does not match PathResolver triplet".into());
    }
    std::fs::create_dir_all(&options.output).map_err(|e| e.to_string())?;
    let directories = directories::Directories::default();
    let batches = batch::Batches::new(&plan, &options, groups)?;
    let mut results = executor::execute(
        &plan,
        options.workers,
        batches.as_ref(),
        |target, slots, release| {
            let mut blocked = Vec::new();
            let mut dependencies = Vec::with_capacity(target.requires.len());
            for &id in &target.requires {
                match slots[id.0].get().expect("dependency metadata is ready") {
                    Nextable::Failed => blocked.push(id),
                    Nextable::Module(dependency) => dependencies.push(dependency),
                    Nextable::Builtin => {}
                }
            }
            let slot = batches.as_ref().and_then(|batch| batch.slot(target.id.0));
            let result = if !blocked.is_empty() {
                release(Nextable::Failed);
                NodeResult::Blocked {
                    file: target.file.clone(),
                    dependencies: blocked,
                }
            } else if matches!(target.input, crate::plan::TargetInput::Builtin(_)) {
                release(Nextable::Builtin);
                NodeResult::Builtin
            } else {
                let mut pending = Some(release);
                let publish = |dependency| {
                    pending.take().unwrap()(Nextable::Module(dependency));
                };
                worker::run(
                    target,
                    &dependencies,
                    &options,
                    &directories,
                    slot,
                    io,
                    &compile,
                    publish,
                )
                .unwrap_or_else(|error| {
                    // An emit or storage failure cannot retract a published hash.
                    if let Some(release) = pending {
                        release(Nextable::Failed);
                    }
                    NodeResult::Failed {
                        file: target.file.clone(),
                        error,
                    }
                })
            };
            if slot.is_none() {
                completed(target, &result);
            }
            result
        },
    );
    if let Some(batches) = batches {
        batches.finish(&mut results, &completed)?;
    }
    let mut seen = std::collections::HashSet::new();
    let mut objects = Vec::new();
    let mut link_inputs = Vec::new();
    for result in &results {
        if let Some(artifact) = result.artifact() {
            if let Some(path) = &artifact.object {
                if seen.insert(path) {
                    objects.push(path.clone());
                }
                link_inputs.push((
                    artifact.manifest.config.module_name.clone(),
                    artifact.object_hash.clone(),
                ));
            }
        }
    }
    link_inputs.sort();
    let link_key = content_hash(
        &serde_json::to_vec(&(
            &options.target,
            &options.compiler_id,
            options.mode,
            &options.compiler_options,
            link_inputs,
        ))
        .map_err(|e| e.to_string())?,
    );
    Ok(BuildReport {
        warnings: results
            .iter()
            .filter_map(NodeResult::artifact)
            .flat_map(|a| a.warnings.clone())
            .collect(),
        results,
        objects,
        link_key,
    })
}

fn validate(plan: &BuildPlan) -> Result<(), String> {
    let mut seen = std::collections::HashSet::new();
    for index in &plan.order {
        let target = plan.targets.get(index.0).ok_or("Invalid target index")?;
        if target.id != *index || !seen.insert(*index) {
            return Err("Duplicate or mismatched target index".into());
        }
        if target
            .requires
            .iter()
            .any(|dependency| !seen.contains(dependency) || dependency == index)
        {
            return Err("Plan is not in dependency-first order".into());
        }
        safe_stem(Path::new(""), &target.module_name)?;
    }
    if seen.len() != plan.targets.len() || !seen.contains(&plan.entry) {
        return Err("Incomplete build plan".into());
    }
    Ok(())
}

fn safe_stem(root: &Path, module: &str) -> Result<PathBuf, String> {
    let mut path = root.to_owned();
    for part in module.split("::") {
        if part.is_empty()
            || part.contains(['/', '\\', ':', '.'])
            || !matches!(
                Path::new(part).components().next(),
                Some(std::path::Component::Normal(_))
            )
        {
            return Err("Invalid artifact module name".into());
        }
        path.push(part);
    }
    Ok(path)
}
