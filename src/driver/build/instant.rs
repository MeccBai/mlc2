//! Ephemeral code generation for build/run --instant and the CGU benchmark.
use super::{
    BuildPlan, Cli, Path, PathResolver, TargetKind, cache, frontend::Generated, grouping, link,
    packages,
};
use mlc_builder::{llvm::IrCompiler, plan::TargetInput, timing::Timer};
use rayon::prelude::*;

pub(super) fn emit(
    cli: &Cli,
    paths: &PathResolver,
    plan: &BuildPlan,
    generated: Generated,
    scratch: &Path,
    artifact: &Path,
    budget: Option<usize>,
    timing: &mut Timer<'_>,
) -> Result<(), String> {
    validate_imports(plan, &generated)?;
    let mut jobs = Vec::new();
    let mut local = Vec::new();
    let mut objects = Vec::new();
    for target in &plan.targets {
        if let TargetInput::Declaration(a) = &target.input {
            let target = &a.manifest.config.target;
            if !target.is_empty() && target != &paths.triplet {
                return Err(format!(
                    "Prebuilt object target {target} does not match {}",
                    paths.triplet
                ));
            }
            if let Some(path) = &a.object {
                objects.push(path.clone());
            }
        }
    }
    for (id, ir) in generated.modules {
        let target = &plan.targets[id];
        let mode = if target.project_source {
            paths.mode
        } else {
            paths.source_mode(&target.file)
        };
        if mode.debug_info() || !target.project_source {
            jobs.push((mode, vec![ir]));
        } else {
            local.push((target.file.clone(), ir));
        }
    }
    if let Some(ir) = generated.supplement {
        if paths.mode.debug_info() {
            jobs.push((paths.mode, vec![ir]));
        } else {
            local.push((plan.targets[plan.entry.0].file.clone(), ir));
        }
    }
    jobs.extend(
        grouping::partition(local.into_iter(), budget.unwrap_or(grouping::TARGET))
            .into_iter()
            .map(|g| (paths.mode, g)),
    );
    timing.mark("partition");
    let emitted = jobs
        .into_par_iter()
        .enumerate()
        .map(|(index, (mode, mut group))| {
            let path = scratch
                .join(format!("combined-{index}"))
                .with_extension(mlc_manifest::object_extension(&paths.triplet));
            IrCompiler::with_optimization(&paths.triplet, mode.optimized())
                .and_then(|compiler| {
                    if group.len() == 1 {
                        compiler.emit_target(group.pop().unwrap(), &path, mode)
                    } else {
                        compiler.emit_combined(group, &path, mode)
                    }
                })
                .map_err(|e| e.to_string())?;
            Ok::<_, String>((path, mode))
        })
        .collect::<Result<Vec<_>, _>>()?;
    timing.mark("combined_object");
    objects.extend(emitted.iter().map(|(p, _)| p.clone()));
    packages::link_inputs(paths, &mut objects, TargetKind::Bin);
    let known = emitted.iter().map(|(p, m)| (p.as_path(), *m)).collect();
    // Never let a previous link key certify an executable replaced by this build.
    match std::fs::remove_file(cache::sidecar(artifact)) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => return Err(e.to_string()),
    }
    link::link(
        cli,
        &objects,
        artifact,
        TargetKind::Bin,
        &paths.triplet,
        paths.mode,
        &known,
    )?;
    timing.mark("link");
    Ok(())
}

// Source-backed prebuilt inputs still require the current dependency interfaces.
// Only visit the upstream closure of those inputs, never the whole project by default.
fn validate_imports(plan: &BuildPlan, generated: &Generated) -> Result<(), String> {
    use mlc_builder::artifacts::{DependencyHash, Manifest, ObjectMode};
    let mut required = vec![false; plan.targets.len()];
    for &id in plan.order.iter().rev() {
        let target = &plan.targets[id.0];
        if matches!(&target.input, TargetInput::Declaration(a) if a.manifest.config.object==ObjectMode::Source)
        {
            required[id.0] = true;
        }
        if required[id.0] {
            for dep in &target.requires {
                required[dep.0] = true;
            }
        }
    }
    let mut hashes: Vec<Option<DependencyHash>> = vec![None; required.len()];
    for &id in &plan.order {
        if !required[id.0] {
            continue;
        }
        let t = &plan.targets[id.0];
        let deps = t
            .requires
            .iter()
            .filter_map(|d| {
                hashes[d.0]
                    .clone()
                    .map(|hash| (plan.targets[d.0].module_name.clone(), hash))
            })
            .collect();
        hashes[id.0] = Some(match &t.input {
            TargetInput::Builtin(_) => continue,
            TargetInput::Declaration(a) => {
                let meta = &a.manifest.config;
                if meta.object == ObjectMode::Source && deps != meta.dependencies {
                    return Err(format!(
                        "Rebuild {} after changes to its dependencies",
                        t.file.display()
                    ));
                }
                a.manifest.dependency_hash()?
            }
            TargetInput::Source { module, .. } => {
                let init = generated
                    .global_inits
                    .iter()
                    .find(|(index, _)| *index == id.0)
                    .map(|(_, name)| name.clone());
                let mut manifest = Manifest::source_interface(module, &t.usings, deps, init)?;
                manifest.symbols.summary = generated.summaries[id.0].clone();
                manifest.symbols.summary.using_table.clone_from(&t.usings);
                manifest.config.symbols_hash = manifest.computed_symbols_hash()?;
                manifest.dependency_hash()?
            }
        });
    }
    Ok(())
}
