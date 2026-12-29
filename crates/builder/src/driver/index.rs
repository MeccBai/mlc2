//! The build publishes only the generated Syntax IR, never a host library or
//! executable request. Indexing is a read-only operation even on a cache miss.
use crate::{
    artifacts::{FORMAT_VERSION, cache, content_hash, semantic_hash},
    paths::PathResolver,
    plan::{BuildPlan, TargetInput},
};
use mlc_diagnostic::{Diagnostic, Report};
use mlc_syntax::parser::out::{TempGlobalStmt as Item, TempModule};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize)]
struct Record {
    input: String,
    generated: TempModule,
}

fn location(paths: &PathResolver, file: &Path) -> Result<PathBuf, String> {
    Ok(paths
        .build_root
        .join("driver-cache")
        .join("index")
        .join(semantic_hash(&(FORMAT_VERSION, &paths.triplet, file))?))
}

fn input(
    paths: &PathResolver,
    text: &str,
    module: &TempModule,
    watch: &mut impl FnMut(&Path),
) -> Result<String, String> {
    let mut drivers = std::collections::BTreeMap::new();
    for (item, _) in module {
        if let Item::Inject(call) = item
            && !drivers.contains_key(&call.target)
        {
            let local = paths
                .local_drivers
                .get(&call.target)
                .map(|path| {
                    watch(path);
                    std::fs::read(path)
                        .map(|bytes| content_hash(&bytes))
                        .map_err(|e| e.to_string())
                })
                .transpose()?;
            drivers.insert(&call.target, local);
        }
    }
    let project = paths.project_root.join("Project.toml");
    watch(&project);
    let manifest = std::fs::read(project).ok().map(|data| content_hash(&data));
    semantic_hash(&(content_hash(text.as_bytes()), manifest, drivers))
}

pub fn publish(
    paths: &PathResolver,
    file: &Path,
    text: &str,
    original: &TempModule,
    generated: &TempModule,
) -> Result<(), String> {
    let path = location(paths, file)?;
    let input = input(paths, text, original, &mut |_| {})?;
    if let Some(old) = cache::read::<Record>(&path)?
        && old.input == input
        && old.generated == *generated
    {
        return Ok(());
    }
    cache::write(
        &path,
        &Record {
            input,
            generated: generated.clone(),
        },
    )
}

pub fn append(
    module: &mut TempModule,
    generated: &mut usize,
    items: TempModule,
    paths: &PathResolver,
    file: &Path,
) {
    module.retain(|(i, _)| match i {
        Item::Inject(_) => false,
        Item::Import(d) => !matches!(d.path(),[name] if paths.is_driver_import(file, name)),
        _ => true,
    });
    *generated = items.len();
    module.extend(items);
}

pub fn restore(
    plan: &mut BuildPlan,
    paths: &PathResolver,
    mut watch: impl FnMut(&Path),
) -> Result<(), Report> {
    let mut warnings = Vec::new();
    let mut changed = false;
    for target in &mut plan.targets {
        let TargetInput::Source {
            module,
            text,
            generated,
            ..
        } = &mut target.input
        else {
            continue;
        };
        let calls = module
            .iter()
            .filter_map(|(item, span)| match item {
                Item::Inject(call) => Some((call, *span)),
                _ => None,
            })
            .collect::<Vec<_>>();
        if calls.is_empty() {
            continue;
        }
        let path = location(paths, &target.file)?;
        watch(&path);
        let wanted = input(paths, text, module, &mut watch);
        let record = cache::read::<Record>(&path)
            .ok()
            .flatten()
            .filter(|r| wanted.as_ref().is_ok_and(|hash| *hash == r.input));
        if let Some(record) = record {
            append(module, generated, record.generated, paths, &target.file);
            changed = true;
        } else {
            for (call, span) in calls {
                warnings.push(Diagnostic::warning(format!(
                    "Missing or stale injection result for {}::{}#. Run `mlc build` to update it.",call.target,call.entry))
                    .at(target.file.to_string_lossy(),text.as_str(),span.start..span.end));
            }
        }
    }
    // Missing declarations would cause cascading unknown-name diagnostics.
    if !warnings.is_empty() {
        return Err(Report::new(warnings));
    }
    if changed {
        plan.expand_usings()?;
    }
    Ok(())
}
