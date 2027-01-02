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
mod frontier;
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
    pub ir_ready: mlc_builder::timing::Timer<'static>,
    pub ctfe: std::collections::BTreeMap<usize, std::path::PathBuf>,
    pub summaries: Vec<artifacts::InterfaceSummary>,
    pub modules: Vec<(usize, String)>,
    pub supplement: Option<String>,
    pub global_inits: Vec<(usize, String)>,
    pub entry_return: Option<LlvmType>,
}

/// Preserve plan order for diagnostics and commits. Nested CTFE must not steal
/// work that can depend on a lease held by the current resolver.
fn ordered_map<T: Sync, R: Send>(items: &[T], map: impl Fn(&T) -> R + Sync + Send) -> Vec<R> {
    use rayon::prelude::*;
    if mlc_instance::parallelism(items.len()) > 1 {
        items.par_iter().map(map).collect()
    } else {
        items.iter().map(map).collect()
    }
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
        false,
    )
    .map(|output| output.unwrap())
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
    cache: Option<(&std::path::Path, &mlc_builder::publication::Batch)>,
    embedded_compiler: Option<&mlc_builder::llvm::IrCompiler>,
    check_only: bool,
) -> Result<Option<Generated>, Report> {
    let mut timing = mlc_builder::timing::Timer::new("frontend");
    let lint = if check_only {
        mlc_builder::schedule::documentation::DocLint::collect(plan)?
    } else {
        Default::default()
    };
    // Cached IR does not retain reference sites. Keep the CTFE cache independent.
    let frontend_root = cache.filter(|_| lint.is_empty()).map(|(root, _)| root);
    let mut macro_calls = Vec::new();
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
        return Ok((!check_only).then_some(generated));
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
    let mut completed = 0;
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
        if lint.is_empty() {
            expansion::expand(plan, &mut parsed_modules, frontend_root, session.dirty()).err()
        } else {
            Pipeline::expand(plan, &mut parsed_modules, Mode::Compile)
                .map(|expanded| macro_calls = expanded.calls)
                .err()
        }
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
    if !inert {
        for id in &plan.order {
            session.expanded(id.0, &parsed_modules[&id.0])?;
        }
        session.invalidate_ctfe();
    }
    let publisher = Pipeline::new(plan, target_layout, Mode::Compile);
    let ctfe_worker = package.ctfe_worker;
    let prepare = |id: mlc_builder::plan::TargetIndex, module| {
        let target = &plan.targets[id.0];
        let codegen = module_configs.get(&id.0).copied().unwrap_or(codegen);
        let file = match &target.input {
            TargetInput::Declaration(manifest)
                if codegen.debug_info && !manifest.manifest.config.source_file.is_empty() =>
            {
                manifest.manifest.config.source_file.clone()
            }
            _ => target.file.to_string_lossy().into_owned(),
        };
        publisher.prepare_declaration(id, module, file, codegen.optimized, ctfe_worker, |config| {
            if !lint.is_empty() {
                config.set_semantic_index(Some(Default::default()));
            }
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
        })
    };
    let inputs: Vec<_> = plan
        .order
        .iter()
        .map(|&id| (id, parsed_modules.remove(&id.0).unwrap()))
        .collect();
    let build = |(id, module): (_, mlc_syntax::parser::out::TempModule)| {
        let cost = frontier::cost(&module);
        (id, cost, prepare(id, module))
    };
    let prepared: Vec<_> = if mlc_instance::parallelism(inputs.len()) > 1 {
        use rayon::prelude::*;
        inputs.into_par_iter().map(build).collect()
    } else {
        inputs.into_iter().map(build).collect()
    };
    if let Some(error) = macro_error {
        // Expansion failed before body analysis. Check declarations in dependency
        // order, independent of the speculative publication window.
        let mut report = Report::from(error);
        for (id, _, declaration) in prepared {
            let ast = publisher.publish_declaration(&mut package, declaration);
            if let Err(errors) = checked(&ast, plan.strict_for(id.0)) {
                report.diagnostics.extend(errors.diagnostics);
                break;
            }
        }
        return Err(report);
    }
    let mut declarations: Vec<_> = (0..plan.targets.len()).map(|_| None).collect();
    let mut costs = vec![0; plan.targets.len()];
    for (id, cost, declaration) in prepared {
        costs[id.0] = cost;
        declarations[id.0] = Some(declaration);
    }
    timing.mark("declaration_prepare");
    let mut frontier = frontier::Frontier::new(plan, rayon::current_num_threads().max(2), costs);
    let mut modules: Vec<_> = (0..plan.targets.len()).map(|_| None).collect();
    let mut published = Vec::new();
    let publish_time = mlc_builder::timing::Accumulator::default();
    {
        let _span = publish_time.start();
        for &id in frontier.reserve(&plan.order) {
            let ast =
                publisher.publish_declaration(&mut package, declarations[id.0].take().unwrap());
            published.push((id, ast));
        }
    }
    timing.mark("export");
    let summary_time = mlc_builder::timing::Accumulator::default();
    while completed < plan.order.len() {
        for (id, ast) in published.drain(..) {
            checked(&ast, plan.strict_for(id.0))?;
            modules[id.0] = Some(ast);
            frontier.publish(id);
        }
        let mut current = Vec::new();
        frontier.require_ready();
        while let Some(id) = frontier.pop_ready() {
            let ast = modules[id.0].take().unwrap();
            if matches!(plan.targets[id.0].input, TargetInput::Source { .. }) {
                session.refresh_imports(plan, id.0);
                if !session.analyze(id.0) && !ast.has_globals() {
                    session.restore_summary(&mut package, id.0);
                    session.replay(plan, id.0)?;
                    modules[id.0] = Some(ast);
                    completed += 1;
                    frontier.complete(id);
                    continue;
                }
                #[cfg(test)]
                incremental::ANALYZED.with_borrow_mut(|ids| ids.push(id.0));
            }
            current.push((id, ast));
        }
        let ids = frontier.reserve(&plan.order);
        let mut ready = current.iter_mut().map(|(_, ast)| ast).collect::<Vec<_>>();
        if !ids.is_empty() {
            let mut replay_error = None;
            let mut publish = |view: &mut PackageSymbolTable| {
                // Only a failed parallel commit calls us twice. Rebuild the
                // consumed syntax from immutable plan inputs on that cold path.
                if !published.is_empty() {
                    published.clear();
                    let restored = Pipeline::load(plan, triplet).and_then(|mut modules| {
                        if !inert {
                            expansion::expand(plan, &mut modules, None, &[])?;
                        }
                        Ok(modules)
                    });
                    match restored {
                        Ok(mut modules) => {
                            for id in ids {
                                declarations[id.0] =
                                    Some(prepare(*id, modules.remove(&id.0).unwrap()));
                            }
                        }
                        Err(error) => {
                            replay_error = Some(error);
                            return;
                        }
                    }
                }
                let _span = publish_time.start();
                for &id in ids {
                    let ast =
                        publisher.publish_declaration(view, declarations[id.0].take().unwrap());
                    let failed = ast.config.is_poisoned();
                    published.push((id, ast));
                    if failed {
                        break;
                    }
                }
            };
            pipeline.analyze_pipelined(&mut package, &mut ready, Some(&mut publish))?;
            if let Some(error) = replay_error {
                return Err(error);
            }
        } else if !ready.is_empty() {
            pipeline.analyze_modules(&mut package, &mut ready)?;
        }
        // Extract from the immutable package, then replay diagnostics and commit
        // in frontier order before any consumer evaluates its cache key.
        let summaries = {
            let _span = summary_time.start();
            let files: Vec<_> = ready
                .iter()
                .map(|ast| {
                    let file = ast.config.file_id();
                    (!ast.config.is_poisoned()
                        && matches!(
                            plan.targets[file.target_index()].input,
                            TargetInput::Source { .. }
                        ))
                    .then_some(file)
                })
                .collect();
            ordered_map(&files, |file| {
                file.map(|id| artifacts::InterfaceSummary::extract(&package, id))
            })
        };
        for (ast, summary) in ready.into_iter().zip(summaries) {
            let id = ast.config.file_id().target_index();
            checked(ast, plan.strict_for(id))?;
            if let Some(summary) = summary {
                session.record_summary(id, summary?);
            }
        }
        completed += current.len();
        for (id, ast) in current {
            modules[id.0] = Some(ast);
            frontier.complete(id);
        }
    }
    let instances = pipeline.finish(&mut package)?;
    timing.record("summary_extract", &summary_time);
    timing.record("declaration_publish", &publish_time);
    timing.mark("analysis");
    names::qualify(&mut package, plan, embedded_compiler.is_some())?;
    timing.mark("link_names");
    if check_only {
        if !lint.is_empty() {
            let mut sites = HashMap::new();
            for ast in modules.iter().flatten() {
                let id = ast.config.file_id().target_index();
                if let Some(index) = ast.config.semantic_index() {
                    sites.insert(id, index.snapshot());
                }
            }
            for call in macro_calls {
                sites.entry(call.owner).or_default().push(
                    mlc_semantic::ast::semantic::Occurrence {
                        symbol: None,
                        span: call.span,
                        ty: call.signature,
                        kind: "macro",
                        definition: Some((
                            FileId::from_target(call.definition.0),
                            call.definition.1,
                        )),
                        parameters: call.parameters,
                    },
                );
            }
            for id in &plan.order {
                if let Some(uses) = sites.get(&id.0) {
                    for warning in lint.check(&plan.targets[id.0], uses) {
                        crate::output::diagnostic(warning);
                    }
                }
            }
        }
        if kind == TargetKind::Bin {
            let id = plan.entry;
            let entry = if session.analyze(id.0) {
                let ast = modules[id.0].as_ref().unwrap();
                output::Module::entry(id, &ast.body, &package)?
            } else {
                session.entry()
            };
            entry.ok_or("Executable entry file must define main")?;
        }
        return Ok(None);
    }
    let asts = plan
        .order
        .iter()
        .map(|&id| (id, modules[id.0].take().unwrap()))
        .collect();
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
        cache.map(|(_, batch)| batch),
    )?;
    timing.mark("save");
    Ok(Some(generated))
}

pub(super) fn host_services() -> mlc_ctfe::HostServices {
    mlc_ctfe::HostServices {
        output: crate::output::ctfe_output,
        check: |ast| checked(ast, false).map_err(|error| error.to_string()),
        qualify: |package, plan| names::qualify(package, plan, false),
        library_roots: |triplet, root| mlc_linker::targets::profile(triplet)?.library_roots(root),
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
