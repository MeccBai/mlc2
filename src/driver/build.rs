mod cgu;
mod grouping;
mod instant;
use super::{Progress, cache, frontend, ir_dump, link, packages, valid_target_name};
use crate::cli::{Cli, Commands};
use colored::Colorize;
use mlc_builder::{
    config::GlobalConfig,
    paths::PathResolver,
    plan::BuildPlan,
    project::{BuildMode, TargetKind},
    schedule::{self, BuildOptions, CompileOutput},
};
use mlc_diagnostic::Report;
use rayon::prelude::*;
use std::{collections::HashMap, path::Path};

pub(super) fn build(
    cli: &Cli,
    global: &GlobalConfig,
    root: &Path,
    entry: &Path,
    name: Option<&str>,
    kind: TargetKind,
    progress: &Progress,
    objects_only: bool,
) -> Result<Option<std::path::PathBuf>, Report> {
    let paths = prepare(cli, global, root, name, progress)?;
    prepared(cli, paths, entry, name, kind, progress, objects_only)
}

pub(super) fn prepare(
    cli: &Cli,
    global: &GlobalConfig,
    root: &Path,
    name: Option<&str>,
    progress: &Progress,
) -> Result<PathResolver, Report> {
    let mut timing = mlc_builder::timing::Timer::new("build");
    progress.stage("Discovering sources", 0);
    let executable = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut paths = if name.is_none() {
        PathResolver::standalone(&executable, root, global)?
    } else {
        PathResolver::new(&executable, root, name, global)?
    };
    if paths.driver && cli.kind.is_some() {
        return Err("Cannot override a driver target with --type".into());
    }
    if !paths.driver
        && let Some(triplet) = &cli.triplet
    {
        mlc_builder::paths::validate_triplet(triplet)?;
        paths.triplet = triplet.clone();
        for dir in &mut paths.imports.lib_dirs {
            *dir = dir.parent().ok_or("Invalid library root")?.join(triplet);
        }
    }
    if !cli.lib_dirs.is_empty() {
        paths.imports.lib_dirs = cli
            .lib_dirs
            .iter()
            .map(|p| root.join(p).join(&paths.triplet))
            .collect();
    }
    let output_root = cli
        .output
        .as_ref()
        .map(|p| root.join(p))
        .unwrap_or_else(|| paths.build_root.clone());
    let mode = if paths.driver {
        paths.mode
    } else {
        cli.build_mode(paths.mode)
    };
    if let Some(max_time) = cli.package_ctfe_max_time {
        paths.ctfe_max_time = max_time;
    }
    paths.configure_output(output_root.clone(), mode);
    if let Some(requirements) = &cli.package_requires {
        paths.requirements = requirements.clone();
    }
    paths.package_identity = cli.package_identity.clone();
    paths.resolve_packages()?;
    packages::prepare(cli, global, &mut paths, progress)?;
    timing.mark("config_packages");
    Ok(paths)
}

pub(super) fn prepared(
    cli: &Cli,
    mut paths: PathResolver,
    entry: &Path,
    name: Option<&str>,
    kind: TargetKind,
    progress: &Progress,
    objects_only: bool,
) -> Result<Option<std::path::PathBuf>, Report> {
    let mut timing = mlc_builder::timing::Timer::new("build");
    let check_only = matches!(cli.command, Commands::Check { .. });
    if cli.instant && (kind != TargetKind::Bin || objects_only) {
        return Err("--instant requires an executable target".into());
    }
    if kind == TargetKind::Driver {
        if !entry.is_file() {
            return Err(format!("Driver Entry must be a source file: {}", entry.display()).into());
        }
        let name = name.ok_or("Missing Driver target name")?;
        let library = paths.driver_library(name);
        if !packages::driver_built(&library) {
            let mut plan = BuildPlan::discover_with_paths(entry, &paths)?;
            super::inject::prepare(&mut plan, &paths, kind, cli.ctfe_out)?;
            super::inject::compile(
                plan,
                &paths,
                name,
                (!check_only).then_some(library.as_path()),
                cli.ctfe_out,
            )?;
        }
        progress.clear();
        if check_only {
            return Ok(None);
        }
        announce(cli, progress, &library);
        return Ok(Some(library));
    }
    let output_root = paths.build_root.clone();
    let mode = paths.mode;
    let output = output_root.join(mode.directory());
    if entry.is_dir() && paths.package_identity.is_none() {
        let name = name.ok_or("Library directory builds require a target name")?;
        if kind == TargetKind::Bin {
            return Err("Binary targets require Entry".into());
        }
        paths.package_identity = Some((entry.to_owned(), name.into()));
    }
    if entry.is_dir()
        && let Some((root, name)) = &paths.package_identity
        && !paths
            .package_root
            .join("packages")
            .canonicalize()
            .is_ok_and(|packages| {
                root.canonicalize()
                    .is_ok_and(|root| root.starts_with(packages))
            })
    {
        mlc_builder::packages::prepare_declarations_in(root, name, &paths.triplet)?;
    }
    let isolated_target = name.filter(|_| progress.multiple_targets);
    if let Some(name) = isolated_target {
        paths.output = paths.output.join(".targets").join(name);
    }
    let debug = mode.debug_info() && (!objects_only || paths.triplet.contains("windows"));
    if debug && !paths.triplet.contains("windows") {
        return Err("Debug line tables currently require a Windows target".into());
    }
    let optimized = mode.optimized();
    let linking = !check_only && !objects_only && !matches!(cli.command, Commands::Ll { .. });
    let stem = name
        .map(str::to_owned)
        .or_else(|| cli.package_identity.as_ref().map(|(_, name)| name.clone()))
        .or_else(|| entry.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .ok_or("Entry has no filename")?;
    let artifact = link::output_path(&output, &stem, kind, &paths.triplet);
    if !valid_target_name(&stem) {
        return Err("Target name must be a filename, not a path".into());
    }

    let outputs = cache::products(&artifact, kind, &paths.triplet, debug);
    let (context, reusable, link_files) = if linking && !cli.instant {
        cache::link_context(cli, &paths, kind, debug)?
    } else {
        (String::new(), false, Vec::new())
    };
    let grouping = grouping::configured()?;
    let grouped = grouping.is_some() || cli.instant;
    if grouping.is_some() && (!linking || kind != TargetKind::Bin || debug) {
        return Err("CGU benchmark requires a non-debug executable".into());
    }
    let deps = if !grouped
        && reusable
        && paths.drivers.is_empty()
        && !cli.ctfe_out
        && cli.package_identity.is_none()
    {
        let mut deps = super::deps::Dependencies::new(
            &paths,
            entry,
            &artifact,
            (&context, kind, mode, isolated_target),
        )?;
        if deps.hit(&paths, progress)? {
            timing.mark("deps_hit");
            packages::copy_runtimes(&paths, &output)?;
            progress.clear();
            announce(cli, progress, &artifact);
            return Ok(Some(artifact));
        }
        Some(deps)
    } else {
        None
    };
    timing.mark("deps_check");
    let syntax = mlc_builder::publication::Batch::new()?;
    let mut plan = if grouped || matches!(cli.command, Commands::Ll { .. }) {
        BuildPlan::discover_with_paths(entry, &paths)?
    } else {
        BuildPlan::discover_pipelined(entry, &paths, deps.as_ref().map(|d| &d.resolved), &syntax)?
    };
    let scratch = if grouped {
        std::fs::create_dir_all(&output).map_err(|e| e.to_string())?;
        Some(tempfile::tempdir_in(&output).map_err(|e| e.to_string())?)
    } else {
        None
    };
    if let Some(dir) = &scratch {
        paths.build_root = dir.path().to_path_buf();
    }
    super::inject::prepare(&mut plan, &paths, kind, cli.ctfe_out)?;
    let module_configs: HashMap<_, _> = plan
        .targets
        .iter()
        .filter(|target| target.artifact_stems.len() > 1)
        .map(|target| {
            let library_mode = paths.source_mode(&target.file);
            let library_optimized = library_mode.optimized();
            let library_debug = library_mode.debug_info() && paths.triplet.contains("windows");
            (
                target.id.0,
                mlc_codegen::CodegenConfig {
                    debug_info: library_debug,
                    optimized: library_optimized,
                },
            )
        })
        .collect();
    progress.stage(
        if check_only {
            "Checking"
        } else {
            "Analyzing and generating IR"
        },
        0,
    );
    timing.mark("discovery");
    let plan = std::sync::Arc::new(plan);
    let generated = frontend::generate_with_module_configs(
        &plan,
        &paths.triplet,
        kind,
        mlc_codegen::CodegenConfig {
            debug_info: debug,
            optimized,
        },
        &module_configs,
        Some(
            scratch
                .as_ref()
                .map(|s| s.path().join("ctfe"))
                .unwrap_or_else(|| {
                    isolated_target.map_or_else(
                        || output_root.join("ctfe"),
                        |name| output_root.join("ctfe/.targets").join(name),
                    )
                }),
        ),
        paths.ctfe_max_time,
        paths.safe(),
        cli.ctfe_out,
        (!grouped && !matches!(cli.command, Commands::Ll { .. }) && !cli.ctfe_out)
            .then_some((paths.output.as_path(), &syntax)),
        None,
        check_only,
    )?;
    let Some(mut generated) = generated else {
        syntax.finish()?;
        progress.clear();
        return Ok(None);
    };
    let mut plan =
        std::sync::Arc::try_unwrap(plan).unwrap_or_else(|_| panic!("frontend retained build plan"));
    if matches!(cli.command, Commands::Ll { .. }) {
        timing.mark("frontend_ll");
        let directory = output_root
            .join("ll")
            .join(mode.directory())
            .join(&paths.triplet);
        let module_directories = module_configs
            .keys()
            .map(|id| {
                (
                    *id,
                    output_root
                        .join("ll")
                        .join(paths.source_mode(&plan.targets[*id].file).directory())
                        .join(&paths.triplet),
                )
            })
            .collect();
        ir_dump::write(&plan, generated, &directory, &module_directories)?;
        return Ok(None);
    }
    timing.mark("frontend");
    if let Some(dir) = scratch {
        instant::emit(
            cli,
            &paths,
            &plan,
            generated,
            dir.path(),
            &artifact,
            grouping,
            &mut timing,
        )?;
        packages::copy_runtimes(&paths, &output)?;
        progress.clear();
        announce(cli, progress, &artifact);
        return Ok(Some(artifact));
    }
    for (id, path) in generated.ctfe {
        // Setup visits every source as an entry. Only that visit owns its
        // published host object, independent of macros expanded by consumers.
        if matches!(cli.command, Commands::Setup { .. }) && id != plan.entry.0 {
            continue;
        }
        plan.targets[id].ctfe = Some(path);
    }
    if isolated_target.is_some() {
        for module in &mut plan.targets {
            if !module.artifact_stems.is_empty() {
                module.artifact_stems = vec![
                    paths.output.join(
                        module
                            .module_name
                            .split("::")
                            .collect::<std::path::PathBuf>(),
                    ),
                ];
            }
        }
    }
    let groups = if linking && kind == TargetKind::Bin && !debug && cli.package_identity.is_none() {
        grouping::project(&plan, &generated.modules, deps.as_ref())
    } else {
        Vec::new()
    };
    let units = if linking
        && kind == TargetKind::Bin
        && mode == mlc_builder::project::BuildMode::Default
        && !cli.ctfe_out
    {
        cgu::partition(&plan, &mut generated.modules)
    } else {
        Vec::new()
    };
    // Partition can replace a module's IR with the first CGU. Only hash
    // the exact text the regular module compiler will receive.
    let mut fingerprints = mlc_builder::timing::Timer::new("fingerprints");
    let module_fingerprints = generated
        .modules
        .par_iter()
        .map(|(id, ir)| {
            (
                plan.targets[*id].module_name.clone(),
                mlc_builder::artifacts::content_hash(ir.as_bytes()),
            )
        })
        .collect();
    fingerprints.mark("ir");
    let modules: HashMap<_, _> = generated.modules.into_iter().collect();
    let global_inits: HashMap<_, _> = generated.global_inits.into_iter().collect();
    let module_options = module_configs
        .iter()
        .map(|(id, codegen)| {
            (
                plan.targets[*id].module_name.clone(),
                mlc_builder::schedule::ModuleOptions {
                    mode: paths.source_mode(&plan.targets[*id].file),
                    compiler_options: vec![
                        format!("library-v2={},{}", codegen.optimized, codegen.debug_info),
                        format!("debug-lines-v3={}", codegen.debug_info),
                    ],
                },
            )
        })
        .collect();
    let options = BuildOptions {
        module_options,
        mode,
        output: paths.output.clone(),
        target: paths.triplet.clone(),
        compiler_id: format!(
            "mlc-build-{}-{}",
            mlc_manifest::BUILD_NUMBER,
            super::SEMANTIC_REVISION
        ),
        compiler_options: vec![format!("kind={kind:?}"), format!("debug-lines-v3={debug}")],
        module_fingerprints,
        workers: rayon::current_num_threads(),
    };
    // The scheduler consumes options. Retain only differing source modes
    // for distinguishing native objects from Release bitcode after LTO.
    let overrides: HashMap<_, _> = options
        .module_options
        .iter()
        .filter(|(_, options)| mode == BuildMode::Release && options.mode != mode)
        .map(|(module, options)| (module.clone(), options.mode))
        .collect();
    let pending = deps.map(|deps| {
        let graph = deps.capture(&plan);
        (deps, graph)
    });
    progress.stage(
        "Compiling modules",
        plan.targets.len() + usize::from(!objects_only && generated.supplement.is_some()),
    );
    let observer = progress.clone();
    timing.mark("prepare_objects");
    let first_request = std::sync::Once::new();
    let compile_modules = || {
        schedule::build_grouped(
            plan,
            groups,
            options,
            move |request| {
                first_request.call_once(|| generated.ir_ready.elapsed("ir_to_object_request"));
                Ok(CompileOutput {
                    summary: generated.summaries[request.target.id.0].clone(),
                    global_init: global_inits.get(&request.target.id.0).cloned(),
                    ir: Some(
                        modules
                            .get(&request.target.id.0)
                            .ok_or("Missing generated module")?
                            .clone(),
                    ),
                })
            },
            move |_, result| observer.node(result),
        )
    };
    let compile_primary = || -> Result<_, String> {
        if units.is_empty() {
            Ok((compile_modules()?, Vec::new()))
        } else {
            let (primary, extra) = rayon::join(compile_modules, || {
                cgu::emit(units, &paths.output, &paths.triplet)
            });
            Ok((primary?, extra?))
        }
    };
    let ((report, extra), supplement) = match generated.supplement.filter(|_| !objects_only) {
        Some(ir) => {
            let (primary, supplement) = rayon::join(compile_primary, || {
                let result = compile_supplement(&paths, ir, optimized, mode);
                if let Ok((_, hit)) = &result {
                    progress.object(*hit);
                    progress.advance();
                }
                result
            });
            (primary?, supplement.map(Some))
        }
        None => (compile_primary()?, Ok(None)),
    };
    timing.mark("object_graph");
    progress.clear();
    for warning in &report.warnings {
        crate::output::warning(warning.clone());
    }
    if !report.succeeded() {
        let failures = report
            .results
            .iter()
            .filter_map(|result| match result {
                mlc_builder::schedule::NodeResult::Failed { file, error } => {
                    Some(format!("{}: {error}", file.display()))
                }
                mlc_builder::schedule::NodeResult::Blocked { file, .. } => Some(format!(
                    "{}: blocked by a failed dependency",
                    file.display()
                )),
                _ => None,
            })
            .collect::<Vec<_>>();
        return Err(format!("Build failed\n{}", failures.join("\n")).into());
    }
    if objects_only {
        syntax.finish()?;
        for path in &report.objects {
            crate::output::artifact("object", path);
        }
        crate::output::info(format!(
            "Prepared {} ({}/{})",
            entry.display(),
            mode.directory(),
            paths.triplet
        ));
        return Ok(None);
    }
    std::fs::create_dir_all(&paths.output).map_err(|e| e.to_string())?;
    let mut objects = report.objects.clone();
    objects.extend(extra);
    packages::link_inputs(&paths, &mut objects, kind);
    let supplement = supplement?;
    if let Some((object, _)) = &supplement {
        objects.push(object.clone());
    }
    let supplement = supplement.map(|(object, _)| object);
    timing.mark("supplement");
    let previous = pending.as_ref().map(|(deps, _)| deps);
    // report.link_key already covers module object digests. Only independent
    // link inputs need their own dependency records.
    let module_objects: std::collections::HashSet<_> = report.objects.iter().collect();
    let inputs: Vec<_> = objects
        .iter()
        .filter(|path| !module_objects.contains(path))
        .chain(&link_files)
        .collect();
    // Collect indexed results before propagating errors so both the link key
    // and the first failing input follow linker order, regardless of -j.
    let object_hashes = inputs
        .into_par_iter()
        .map(|path| {
            super::deps::Dependencies::link_hash(previous, path)
                .map(|digest| (path.clone(), digest))
        })
        .collect::<Vec<_>>()
        .into_iter()
        .collect::<Result<Vec<_>, _>>()?;
    let link_key = mlc_builder::artifacts::semantic_hash(&(
        &report.link_key,
        &context,
        &objects,
        &object_hashes,
    ))?;
    progress.stage("Linking", 1);
    let link_hit = reusable && outputs.iter().all(|file| cache::matches(file, &link_key));
    timing.mark("link_hashes");
    let mut link_target = || -> Result<(), String> {
        if !link_hit {
            let known = if mode == BuildMode::Release && kind != TargetKind::Static {
                link::release_inputs(&report.results, &overrides, supplement.as_deref())
            } else {
                HashMap::new()
            };
            link::link(cli, &objects, &artifact, kind, &paths.triplet, mode, &known)?;
            timing.mark("link");
            for file in &outputs {
                cache::record(file, &link_key)?;
            }
        }
        packages::copy_runtimes(&paths, &output)?;
        timing.mark("link_records");
        Ok(())
    };
    let prepared = if let Some((deps, graph)) = pending {
        let (linked, prepared) = mlc_builder::publication::prepare_while(link_target, || {
            deps.prepare(
                &paths,
                graph,
                &report,
                object_hashes,
                supplement.as_deref(),
                &link_key,
            )
        });
        linked?;
        Some(prepared)
    } else {
        link_target()?;
        None
    };
    timing.mark("deps_ready");
    syntax.finish()?;
    timing.mark("syntax_wait");
    if let Some(prepared) = prepared {
        prepared?.commit(&outputs)?;
    }
    timing.mark("publish");
    progress.link(link_hit);
    progress.advance();
    progress.clear();
    announce(cli, progress, &artifact);
    Ok(Some(artifact))
}

fn announce(cli: &Cli, progress: &Progress, artifact: &Path) {
    if cli.package_identity.is_none() {
        crate::output::artifact("linked", artifact);
    }

    if cli.package_identity.is_none() && !progress.multiple_targets {
        crate::output::info(format!(
            "{} {}",
            "Built".bright_green(),
            artifact.display().to_string().underline()
        ));
    }
}

fn compile_supplement(
    paths: &PathResolver,
    ir: String,
    optimized: bool,
    mode: BuildMode,
) -> Result<(std::path::PathBuf, bool), String> {
    let timer = mlc_builder::timing::Timer::new("build");
    std::fs::create_dir_all(&paths.output).map_err(|e| e.to_string())?;
    let object = paths
        .output
        .join("__mlc_instances")
        .with_extension(mlc_manifest::object_extension(&paths.triplet));
    let key = mlc_builder::artifacts::semantic_hash(&(
        &paths.triplet,
        mlc_manifest::BUILD_NUMBER,
        &ir,
        optimized,
        optimized.then_some(mlc_builder::llvm::OPTIMIZATION_PIPELINE),
    ))?;
    let hit = cache::matches(&object, &key);
    if !hit {
        mlc_builder::llvm::IrCompiler::with_optimization(&paths.triplet, optimized)
            .map_err(|e| e.to_string())?
            .emit_target(ir, &object, mode)
            .map_err(|e| e.to_string())?;
        cache::record(&object, &key)?;
    }
    timer.elapsed("supplement_object");
    Ok((object, hit))
}
