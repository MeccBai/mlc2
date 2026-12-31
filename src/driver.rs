use mlc_diagnostic::Report;
mod build;
mod cache;
mod clean;
mod deps;
mod embedded;
mod frontend;
mod inject;

// Invalidate successful checks without changing the package symbol format.
const SEMANTIC_REVISION: &str = "inline-macro-places-v1";
mod initialize;
mod ir_dump;
mod link;
mod packages;
mod progress;
mod setup;
mod targets;
use crate::cli::{Cli, Commands};
use build::build;
use mlc_builder::{config::GlobalConfig, project::TargetKind};
use progress::Progress;
use std::path::{Path, PathBuf};

pub fn run(cli: Cli) -> Result<i32, Report> {
    if cli.instant
        && !matches!(
            cli.command,
            Commands::Build { .. } | Commands::Check { .. } | Commands::Run { .. }
        )
    {
        return Err("--instant requires build, check or run".into());
    }
    let operation = match &cli.command {
        Commands::Install { .. } => Some("Install"),
        Commands::Build { .. } => Some("Build"),
        Commands::Check { .. } => Some("Check"),
        Commands::Setup { .. } => Some("Setup"),
        Commands::Fmt { .. } => Some("Format"),
        _ => None,
    };
    let progress = Progress::new(operation);
    let result = if matches!(
        cli.command,
        Commands::Build { .. }
            | Commands::Check { .. }
            | Commands::Run { .. }
            | Commands::Ll { .. }
            | Commands::Setup { .. }
            | Commands::Install { .. }
    ) {
        with_build_pool(cli.jobs, |pool| pool.install(|| run_inner(cli, &progress)))?
    } else {
        run_inner(cli, &progress)
    };
    progress.finish(result.is_ok());
    result
}

fn with_build_pool<T>(
    jobs: Option<usize>,
    run: impl FnOnce(&rayon::ThreadPool) -> T,
) -> Result<T, Report> {
    let jobs = jobs.unwrap_or_else(|| std::thread::available_parallelism().map_or(1, usize::from));
    if jobs == 0 {
        return Err("--jobs must be greater than zero".into());
    }
    rayon::ThreadPoolBuilder::new()
        .num_threads(jobs)
        .stack_size(8 * 1024 * 1024)
        .thread_name(|i| format!("mlc-build-{i}"))
        // Join workers and run LLVM thread-local destructors before the CLI exits.
        .build_scoped(|worker| worker.run(), run)
        .map_err(|e| format!("Cannot create build worker pool: {e}").into())
}

#[test]
fn shared_pool_respects_jobs_and_defaults_to_available_cpus() {
    assert!(with_build_pool(Some(0), |_| ()).is_err());
    let available = std::thread::available_parallelism().map_or(1, usize::from);
    for (option, count) in [(Some(1), 1), (Some(6), 6), (None, available)] {
        let sizes = with_build_pool(option, |pool| {
            pool.broadcast(|_| rayon::current_num_threads())
        })
        .unwrap();
        assert_eq!(sizes, vec![count; count]);
    }
}

fn symbols_convert(
    cli: &Cli,
    root: &PathBuf,
    input: &PathBuf,
    module: &Option<String>,
) -> Result<i32, Report> {
    let input = root.join(input);
    if !input.is_file() {
        return Err(format!(
            "Declaration input not found\nExpected path: {}",
            input.display()
        )
        .into());
    }
    let output = cli
        .output
        .clone()
        .unwrap_or_else(|| input.with_extension(mlc_manifest::SYMBOL_EXTENSION));
    match input.extension().and_then(|extension| extension.to_str()) {
        Some(mlc_manifest::C_HEADER_EXTENSION) => {
            let name = module
                .as_deref()
                .or_else(|| input.file_stem().and_then(|stem| stem.to_str()))
                .ok_or("Header has no valid module name")?;
            let target = cli
                .triplet
                .as_deref()
                .unwrap_or(mlc_builder::paths::HOST_TRIPLET);
            mlc_builder::artifacts::convert_c_header(&input, &output, name, target)?;
        }
        Some(mlc_manifest::TOML_EXTENSION) => {
            mlc_builder::artifacts::convert_toml(&input, &output)?
        }
        _ => return Err("symbols accepts only .h or .toml input".into()),
    }
    crate::output::artifact("symbols", &output);
    crate::output::info(format!("Written {}", output.display()));
    return Ok(0);
}

fn run_inner(cli: Cli, progress: &Progress) -> Result<i32, Report> {
    let root = std::env::current_dir().map_err(|e| e.to_string())?;
    match &cli.command {
        Commands::Install { package } => packages::install(&cli, &root, package, progress),
        Commands::Clean { all } => {
            clean::run(&root, cli.output.as_deref(), *all).map_err(Into::into)
        }
        Commands::Setup { packages } => setup::run(&cli, packages, progress),
        Commands::Init { project } => initialize::run(&root, project).map_err(Into::into),
        Commands::Fmt { .. } => Err("Use mlc fmt to invoke the formatting worker".into()),
        Commands::Symbols { input, module } => symbols_convert(&cli, &root, input, module),
        Commands::Example { .. } => Err("Use mlc example to invoke the example browser".into()),
        Commands::Ll { input } => {
            let global = load_config(&root, &cli)?;
            build(
                &cli,
                &global,
                &root,
                input,
                None,
                cli.kind.map(Into::into).unwrap_or(TargetKind::Bin),
                progress,
                false,
            )?;
            Ok(0)
        }
        Commands::Build { target } | Commands::Check { target } => {
            let targets = if let Some(source) = targets::source(&root, target.as_deref()) {
                vec![source]
            } else {
                let project = targets::load_project_file(&root)?;
                if project.project.embedded && cli.instant {
                    return Err("--instant requires a native executable".into());
                }
                if project.project.embedded {
                    return embedded::run(&cli, &root, &project);
                }
                targets::for_build(&root, project.project, target.as_deref())?
            };
            let global = load_config(&root, &cli)?;
            if targets.len() > 1 {
                return build_targets(cli, &global, &root, targets, progress);
            }
            let (entry, name, kind) = &targets[0];
            build(
                &cli,
                &global,
                &root,
                entry,
                name.as_deref(),
                cli.kind.map(Into::into).unwrap_or(*kind),
                progress,
                false,
            )?;
            Ok(0)
        }
        Commands::Run { target, args } => {
            run_target(&cli, &root, target.as_deref(), args, progress)
        }
    }
}

fn load_config(root: &Path, cli: &Cli) -> Result<GlobalConfig, Report> {
    let Some(path) = &cli.config else {
        return GlobalConfig::load_default().map_err(Into::into);
    };
    let path = root.join(path);
    if !path.is_file() {
        return Err(format!(
            "Configuration file not found\nExpected path: {}",
            path.display()
        )
        .into());
    }
    GlobalConfig::load(&path).map_err(Into::into)
}

fn run_target(
    cli: &Cli,
    root: &Path,
    requested: Option<&str>,
    args: &[std::ffi::OsString],
    progress: &Progress,
) -> Result<i32, Report> {
    let (entry, name, kind) = match targets::source(root, requested) {
        Some(source) => source,
        None => targets::for_run(root, targets::load_project(root)?, requested)?,
    };
    if kind != TargetKind::Bin
        || cli
            .kind
            .is_some_and(|kind| TargetKind::from(kind) != TargetKind::Bin)
    {
        return Err(
            "mlc run requires a bin target; static and shared libraries cannot be run".into(),
        );
    }
    let global = load_config(root, cli)?;
    let artifact = build(
        cli,
        &global,
        root,
        &entry,
        name.as_deref(),
        TargetKind::Bin,
        progress,
        false,
    )?
    .ok_or("Build did not produce an executable")?;
    let mut command = std::process::Command::new(&artifact);
    command.args(args);
    let run_error = |error| format!("Cannot run {}: {error}", artifact.display());
    let status = if crate::output::enabled() {
        let output = command.output().map_err(run_error)?;
        crate::output::program(&output);
        output.status
    } else {
        command.status().map_err(run_error)?
    };
    Ok(crate::output::program_status(status))
}

fn build_targets(
    cli: Cli,
    global: &GlobalConfig,
    root: &Path,
    targets: Vec<targets::Selection>,
    progress: &Progress,
) -> Result<i32, Report> {
    use rayon::prelude::*;
    let mut names = std::collections::HashSet::new();
    for (_, name, _) in &targets {
        let name = name.as_deref().expect("project target name");
        if !valid_target_name(name) || !names.insert(name.to_lowercase()) {
            return Err(format!("Invalid or duplicate project target name: {name}").into());
        }
    }
    progress.stage("Building project targets", targets.len());
    let nested = progress.for_targets();
    // Source packages can recursively build into the same cache. Prepare them
    // before dispatch, without holding a mutex across nested pool operations.
    let prepared: Vec<_> = targets
        .into_iter()
        .map(|(entry, name, kind)| {
            let paths = build::prepare(&cli, global, root, name.as_deref(), &nested);
            (entry, name, kind, paths)
        })
        .collect();
    let failures: Vec<_> = prepared
        .into_par_iter()
        .map(|(entry, name, kind, paths)| {
            let result = paths.and_then(|paths| {
                build::prepared(
                    &cli,
                    paths,
                    &entry,
                    name.as_deref(),
                    cli.kind.map(Into::into).unwrap_or(kind),
                    &nested,
                    false,
                )
            });
            progress.target_finished(result.as_ref().ok().and_then(|a| a.as_deref()));
            result.err()
        })
        .collect::<Vec<_>>()
        .into_iter()
        .flatten()
        .collect();
    if failures.is_empty() {
        return Ok(0);
    }
    Err(Report::new(
        failures
            .into_iter()
            .flat_map(|report| report.diagnostics)
            .collect(),
    ))
}

fn valid_target_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', ':'])
}
