use mlc_diagnostic::{Diagnostic, Report};
// Package analysis stays local; only finished IR crosses build worker boundaries.
use mlc_builder::{
    artifacts,
    plan::{BuildPlan, TargetInput},
    project::TargetKind,
};
use mlc_codegen::instruction::LlvmType;
use mlc_semantic::ast::{AbstractSyntaxTree, config::FileId, symbols::PackageSymbolTable};
use std::collections::HashMap;
#[cfg(test)]
mod elir_tests;
#[cfg(test)]
mod enum_tests;
#[cfg(test)]
mod examples_tests;
mod expansion;
mod incremental;
mod names;
mod output;
mod startup;
#[cfg(test)]
mod startup_tests;
#[cfg(test)]
mod string_tests;
#[cfg(test)]
#[path = "../../tests/support/mod.rs"]
mod test_support;
#[cfg(test)]
mod tests;

pub struct Generated {
    pub ctfe: std::collections::BTreeMap<usize, std::path::PathBuf>,
    pub summaries: Vec<artifacts::InterfaceSummary>,
    pub modules: Vec<(usize, String)>,
    pub supplement: Option<String>,
    pub global_inits: Vec<(usize, String)>,
    pub entry_return: Option<LlvmType>,
}

#[cfg(test)]
pub fn generate(plan: &BuildPlan, triplet: &str, kind: TargetKind) -> Result<Generated, String> {
    generate_with_module_configs(
        &std::sync::Arc::new(plan.clone()),
        triplet,
        kind,
        mlc_codegen::CodegenConfig::default(),
        &HashMap::new(),
        None,
        std::time::Duration::from_secs(3),
        Default::default(),
        false,
        None,
        None,
    )
    .map_err(|report| report.to_string())
}

pub fn generate_with_module_configs(
    plan: &std::sync::Arc<BuildPlan>,
    triplet: &str,
    kind: TargetKind,
    codegen: mlc_codegen::CodegenConfig,
    module_configs: &HashMap<usize, mlc_codegen::CodegenConfig>,
    cache_root: Option<std::path::PathBuf>,
    ctfe_max_time: std::time::Duration,
    safe: mlc_builder::project::SafeConfig,
    ctfe_out: bool,
    frontend_root: Option<&std::path::Path>,
    embedded_compiler: Option<&mlc_builder::llvm::IrCompiler>,
) -> Result<Generated, Report> {
    let mut timing = mlc_builder::timing::Timer::new("frontend");
    let inert = expansion::inert(plan);
    let mut session = incremental::Session::open(
        plan,
        frontend_root,
        (
            triplet,
            kind,
            codegen.debug_info,
            codegen.optimized,
            module_configs
                .iter()
                .map(|(id, c)| (*id, (c.debug_info, c.optimized)))
                .collect::<std::collections::BTreeMap<_, _>>(),
            safe,
            ctfe_max_time,
            inert,
        ),
    )?;
    if let Some(generated) = session.complete(plan) {
        for id in &plan.order {
            session.replay(plan, id.0)?;
        }
        timing.mark("cache_hit");
        return Ok(generated);
    }
    timing.mark("cache_check");
    let cache_root = cache_root.unwrap_or_else(|| {
        plan.targets[plan.entry.0]
            .file
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."))
            .join("build/ctfe")
    });
    let target_layout = match embedded_compiler {
        Some(compiler) => compiler.target_layout(),
        None => mlc_builder::llvm::IrCompiler::init(triplet)
            .map_err(|error| error.to_string())?
            .target_layout(),
    };
    let mut package = PackageSymbolTable::new();
    let mut asts = vec![];
    use mlc_builder::frontend::{Mode, Pipeline};
    // An inert graph's input digest already covers every declaration. A
    // downstream module may still need its body if an upstream summary changes.
    let mut parsed_modules = if inert {
        session.invalidate_ctfe();
        session.load_declarations(plan, triplet)?
    } else {
        Pipeline::load(plan, triplet)?
    };
    timing.mark("load");
    let macro_error = if inert {
        None
    } else {
        expansion::expand(plan, &mut parsed_modules, frontend_root, session.dirty()).err()
    };
    timing.mark("macros");
    let executor = std::sync::Arc::new(mlc_ctfe::LazyExecutor::new(
        std::sync::Arc::clone(plan),
        triplet.to_owned(),
        mlc_ctfe::Options {
            cache_root,
            max_time: ctfe_max_time,
            show_output: ctfe_out,
        },
        host_services(),
    ));
    let _constant_executor = mlc_semantic::constant_eval::install(executor.clone());
    timing.mark("ctfe_setup");
    let mut pipeline = Pipeline::new(plan, target_layout, Mode::Compile);
    for id in &plan.order {
        let target = &plan.targets[id.0];
        let module = parsed_modules.remove(&id.0).unwrap();
        if !inert {
            session.expanded(id.0, &module)?;
        }
        let codegen = module_configs.get(&id.0).copied().unwrap_or(codegen);
        let file = match &target.input {
            TargetInput::Declaration(manifest)
                if codegen.debug_info && !manifest.manifest.config.source_file.is_empty() =>
            {
                manifest.manifest.config.source_file.clone()
            }
            _ => target.file.to_string_lossy().into_owned(),
        };
        let ast = pipeline.export(
            &mut package,
            *id,
            module,
            file,
            codegen.optimized,
            |config| {
                config.set_statement_locations(codegen.debug_info);
                if codegen.debug_info && !matches!(target.input, TargetInput::Source { .. }) {
                    if let TargetInput::Declaration(artifact) = &target.input
                        && let Some(text) = &artifact.source_text
                    {
                        config.set_source_lines(mlc_syntax::lexer::LineTable::new(text));
                    } else if let Ok(text) = std::fs::read_to_string(config.current_file()) {
                        config.set_source_lines(mlc_syntax::lexer::LineTable::new(&text));
                    }
                }
            },
        );
        if let Err(mut error) = checked(&ast, plan.strict_for(id.0)) {
            if let Some(macro_error) = macro_error {
                error.diagnostics.insert(0, Diagnostic::error(macro_error));
            }
            return Err(error);
        }
        asts.push((*id, ast));
    }
    if let Some(error) = macro_error {
        return Err(error.into());
    }
    if !inert {
        session.invalidate_ctfe();
    }
    timing.mark("export");
    // plan.order is already topological. Reuse its dense IDs to group ready
    // modules in one pass without rebuilding the graph or cloning any AST.
    let mut depth = vec![0; plan.targets.len()];
    let mut waves = Vec::new();
    for (id, ast) in &mut asts {
        let level = plan.targets[id.0]
            .requires
            .iter()
            .map(|dep| depth[dep.0] + 1)
            .max()
            .unwrap_or(0);
        depth[id.0] = level;
        if level == waves.len() {
            waves.push(Vec::new());
        }
        waves[level].push((*id, ast));
    }
    for wave in waves {
        let mut ready = Vec::with_capacity(wave.len());
        for (id, ast) in wave {
            if matches!(plan.targets[id.0].input, TargetInput::Source { .. }) {
                session.refresh_imports(plan, id.0);
                if !session.analyze(id.0) && !ast.has_globals() {
                    session.restore_summary(&mut package, id.0);
                    session.replay(plan, id.0)?;
                    continue;
                }
                #[cfg(test)]
                incremental::ANALYZED.with_borrow_mut(|ids| ids.push(id.0));
            }
            ready.push(ast);
        }
        if ready.is_empty() {
            continue;
        }
        pipeline.analyze_modules(&mut package, &mut ready)?;
        // Publish summaries before evaluating the next wave's cache keys.
        for ast in ready {
            let file = ast.config.file_id();
            let id = file.target_index();
            checked(ast, plan.strict_for(id))?;
            if matches!(plan.targets[id].input, TargetInput::Source { .. }) {
                session.record_summary(id, artifacts::InterfaceSummary::extract(&package, file)?);
            }
        }
    }
    let instances = pipeline.finish(&mut package)?;
    timing.mark("analysis");
    names::qualify(&mut package, plan, embedded_compiler.is_some())?;
    let output::Output {
        mut generated,
        entry,
        any_instances,
    } = output::OutputPlan {
        plan,
        triplet,
        kind,
        codegen,
        module_configs,
        safe,
    }
    .emit(&mut package, asts, instances, &mut session, &mut timing)?;
    if kind != TargetKind::Bin {
        generated.ctfe = executor.package_objects()?;
    }
    session.save(
        &generated,
        entry,
        any_instances,
        executor.take_dependencies(),
    )?;
    timing.mark("save");
    Ok(generated)
}

pub(super) fn host_services() -> mlc_ctfe::HostServices {
    mlc_ctfe::HostServices {
        output: crate::output::ctfe_output,
        check: |ast| checked(ast, false).map_err(|error| error.to_string()),
        qualify: |package, plan| names::qualify(package, plan, false),
        library_roots: |triplet, root| super::link::targets::profile(triplet)?.library_roots(root),
        repository: std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
    }
}

fn report_warnings(strict: bool, warnings: impl Iterator<Item = Diagnostic>) -> Result<(), Report> {
    let mut errors = vec![];
    for diagnostic in warnings {
        crate::output::source_warning(strict, diagnostic, &mut errors);
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(Report::new(errors))
    }
}

fn checked(ast: &AbstractSyntaxTree, strict: bool) -> Result<(), Report> {
    if !ast.config.is_poisoned() && ast.config.warning_handle().warnings.is_empty() {
        return Ok(());
    }
    let file = &ast.config.error_handle().file;
    let source: std::sync::Arc<str> = std::fs::read_to_string(file).unwrap_or_default().into();
    let warnings = ast.config.warning_handle().warnings.iter().map(|info| {
        Diagnostic::warning(info.warning.to_string()).at(
            file.clone(),
            source.clone(),
            info.span.start..info.span.end,
        )
    });
    let mut result = report_warnings(strict, warnings);
    if ast.config.is_poisoned() {
        let mut errors = ast.config.error_handle().diagnostics(source);
        if let Err(warnings) = result {
            errors.extend(warnings.diagnostics);
        }
        result = Err(Report::new(errors));
    }
    result
}
