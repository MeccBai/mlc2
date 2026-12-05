use super::{Progress, cache, frontend, ir_dump, link, packages, valid_target_name};
use crate::cli::{Cli, Commands};
use colored::Colorize;
use mlc_builder::{
    config::GlobalConfig,
    paths::PathResolver,
    plan::BuildPlan,
    project::TargetKind,
    schedule::{self, BuildOptions, CompileOutput},
};
use mlc_core::diagnostic::Report;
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
    progress.stage("Discovering sources", 0);
    let executable = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut paths = if name.is_none() {
        PathResolver::standalone(&executable, root, global)?
    } else {
        PathResolver::new(&executable, root, name, global)?
    };
    if let Some(triplet) = &cli.triplet {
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
    let mode = cli.build_mode(paths.mode);
    if let Some(max_time) = cli.package_ctfe_max_time {
        paths.ctfe_max_time = max_time;
    }
    if cli.package_std_type.is_some() {
        paths.std_type = cli.package_std_type;
    }
    paths.configure_output(output_root.clone(), mode);
    if let Some(requirements) = &cli.package_requires {
        paths.requirements = requirements.clone();
    }
    paths.package_identity = cli.package_identity.clone();
    {
        // Package preparation can recursively build into shared installation caches.
        static PACKAGE_PREPARATION: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = (progress.multiple_targets && name.is_some())
            .then(|| PACKAGE_PREPARATION.lock().unwrap());
        paths.resolve_packages()?;
        packages::prepare(cli, global, &mut paths, progress)?;
    }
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
    {
        mlc_builder::packages::prepare_declarations_in(root, name, &paths.triplet)?;
    }
    let mut plan = BuildPlan::discover_with_paths(entry, &paths)?;
    let isolated_target = name.filter(|_| progress.multiple_targets);
    if let Some(name) = isolated_target {
        paths.output = paths.output.join(".targets").join(name);
    }
    let debug = mode.debug_info() && (!objects_only || paths.triplet.contains("windows"));
    if debug && !paths.triplet.contains("windows") {
        return Err("Debug line tables currently require a Windows target".into());
    }
    let optimized = if cli.no_optimize {
        false
    } else {
        cli.optimize || mode.optimized()
    };
    let mut optimize = if optimized {
        mlc_optimizer::OptimizeConfig::enabled()
    } else {
        mlc_optimizer::OptimizeConfig::disabled()
    };
    if objects_only {
        optimize.unused_function_elimination = false;
    }
    let std_mode = paths.std_mode();
    let module_configs: HashMap<_, _> = plan
        .targets
        .iter()
        .filter(|target| target.artifact_stems.len() > 1)
        .map(|target| {
            let library_mode = if PathResolver::is_std_module(&target.module_name) {
                std_mode
            } else {
                mode
            };
            let library_optimized = library_mode.optimized();
            let library_debug = library_mode.debug_info() && paths.triplet.contains("windows");
            let mut optimize = if library_optimized {
                mlc_optimizer::OptimizeConfig::enabled()
            } else {
                mlc_optimizer::OptimizeConfig::disabled()
            };
            // A shared library object must retain helpers independently of this consumer.
            optimize.unused_function_elimination = false;
            (
                target.id.0,
                (
                    optimize,
                    mlc_codegen::CodegenConfig {
                        debug_info: library_debug,
                        optimized: library_optimized,
                    },
                ),
            )
        })
        .collect();
    progress.stage("Analyzing and generating IR", 0);
    let generated = frontend::generate_with_module_configs(
        &plan,
        &paths.triplet,
        kind,
        optimize,
        mlc_codegen::CodegenConfig {
            debug_info: debug,
            optimized,
        },
        mode.optimized(),
        &module_configs,
        Some(isolated_target.map_or_else(
            || output_root.join("ctfe"),
            |name| output_root.join("ctfe/.targets").join(name),
        )),
        paths.ctfe_max_time,
        cli.ctfe_out,
        None,
    )?;
    if matches!(cli.command, Commands::Ll { .. }) {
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
                        .join(
                            if PathResolver::is_std_module(&plan.targets[*id].module_name) {
                                std_mode
                            } else {
                                mode
                            }
                            .directory(),
                        )
                        .join(&paths.triplet),
                )
            })
            .collect();
        ir_dump::write(&plan, generated, &directory, &module_directories)?;
        return Ok(None);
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
    let module_fingerprints = generated
        .modules
        .iter()
        .map(|(id, ir)| {
            (
                plan.targets[*id].module_name.clone(),
                mlc_builder::artifacts::content_hash(ir.as_bytes()),
            )
        })
        .collect();
    let modules: HashMap<_, _> = generated.modules.into_iter().collect();
    let global_inits: HashMap<_, _> = generated.global_inits.into_iter().collect();
    let module_options = module_configs
        .iter()
        .map(|(id, (optimize, codegen))| {
            (
                plan.targets[*id].module_name.clone(),
                mlc_builder::schedule::ModuleOptions {
                    optimize: codegen.optimized,
                    compiler_options: vec![
                        format!("library-v2={},{}", codegen.optimized, codegen.debug_info),
                        format!("optimizer={optimize:?}"),
                        format!("debug-lines-v3={}", codegen.debug_info),
                    ],
                },
            )
        })
        .collect();
    let options = BuildOptions {
        module_options,
        optimize: optimized,
        output: paths.output.clone(),
        target: paths.triplet.clone(),
        compiler_id: format!("mlc-build-{}", mlc_manifest::BUILD_NUMBER),
        compiler_options: vec![
            format!("kind={kind:?}"),
            format!("optimizer={optimize:?}"),
            format!("debug-lines-v3={debug}"),
        ],
        module_fingerprints,
        workers: cli.jobs.unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map(usize::from)
                .unwrap_or(1)
        }),
    };
    if options.workers == 0 {
        return Err("--jobs must be greater than zero".into());
    }
    progress.stage("Compiling modules", plan.targets.len());
    let observer = progress.clone();
    let report = schedule::build_with_progress(
        plan,
        options,
        move |request| {
            Ok(CompileOutput {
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
    )?;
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
    let mut objects = report.objects;
    packages::link_inputs(&paths, &mut objects, kind);
    if let Some(ir) = generated.supplement {
        progress.stage("Compiling generic instances", 1);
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
                .emit(ir, &object)
                .map_err(|e| e.to_string())?;
            cache::record(&object, &key)?;
        }
        progress.object(hit);
        progress.advance();
        objects.push(object);
    }
    let stem = name
        .map(str::to_owned)
        .or_else(|| cli.package_identity.as_ref().map(|(_, name)| name.clone()))
        .or_else(|| entry.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .ok_or("Entry has no filename")?;
    let artifact = link::output_path(&output, &stem, kind, &paths.triplet);
    if !valid_target_name(&stem) {
        return Err("Target name must be a filename, not a path".into());
    }
    let object_hashes = objects
        .iter()
        .map(|path| {
            std::fs::read(path)
                .map(|bytes| (path.clone(), mlc_builder::artifacts::content_hash(&bytes)))
                .map_err(|error| error.to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    let linker = if kind == TargetKind::Static {
        link::archiver_path(cli)?
    } else {
        link::linker_path(cli, &paths.triplet)?
    };
    let tool = cache::tool_identity(&linker);
    let lld = if kind == TargetKind::Static {
        None
    } else {
        Some(link::runtime_identity(cli, &paths.triplet)?)
    };
    let environment = [
        "PATH",
        "LIB",
        "LIBPATH",
        "INCLUDE",
        "WindowsSdkDir",
        "VCToolsInstallDir",
    ]
    .map(|name| {
        (
            name,
            std::env::var_os(name).map(|value| value.to_string_lossy().into_owned()),
        )
    });
    let link_key = mlc_builder::artifacts::semantic_hash(&(
        &report.link_key,
        "native-lld-table-v2",
        debug,
        &paths.triplet,
        format!("{kind:?}"),
        &cli.linker,
        &cli.archiver,
        &cli.link_args,
        object_hashes,
        &tool,
        &lld,
        environment,
    ))?;
    // Extra linker arguments may reference external libraries/scripts that are
    // not represented in our dependency graph. Relink conservatively in that case.
    progress.stage("Linking", 1);
    let link_hit = tool.is_some()
        && cli.link_args.is_empty()
        && (kind != TargetKind::Shared
            || !paths.triplet.contains("windows")
            || cache::matches(
                &artifact.with_extension(mlc_manifest::WINDOWS_LIBRARY_EXTENSION),
                &link_key,
            ))
        && cache::matches(&artifact, &link_key)
        && (!debug
            || kind == TargetKind::Static
            || cache::matches(
                &artifact.with_extension(mlc_manifest::PDB_EXTENSION),
                &link_key,
            ));
    if !link_hit {
        link::link(cli, &objects, &artifact, kind, &paths.triplet, debug)?;
        if debug && kind != TargetKind::Static {
            cache::record(
                &artifact.with_extension(mlc_manifest::PDB_EXTENSION),
                &link_key,
            )?;
        }
        if kind == TargetKind::Shared && paths.triplet.contains("windows") {
            cache::record(
                &artifact.with_extension(mlc_manifest::WINDOWS_LIBRARY_EXTENSION),
                &link_key,
            )?;
        }
        cache::record(&artifact, &link_key)?;
    }
    packages::copy_runtimes(&paths, &output)?;
    if cli.package_identity.is_none() {
        crate::output::artifact("linked", &artifact);
    }
    progress.link(link_hit);
    progress.advance();
    progress.clear();
    if cli.package_identity.is_none() && !progress.multiple_targets {
        crate::output::info(format!(
            "{} {}",
            "Built".bright_green(),
            artifact.display().to_string().underline()
        ));
    }
    Ok(Some(artifact))
}
