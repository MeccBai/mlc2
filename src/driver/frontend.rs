use mlc_diagnostic::{Diagnostic, Report};
// Package analysis stays local; only finished IR crosses build worker boundaries.
use mlc_builder::{
    artifacts,
    plan::{BuildPlan, TargetInput},
    project::TargetKind,
};
use mlc_codegen::instruction::LlvmType;
use mlc_core::ast::{AbstractSyntaxTree, config::FileId, symbols::PackageSymbolTable};
use std::collections::HashMap;
#[cfg(test)]
mod eir_tests;
#[cfg(test)]
mod enum_tests;
#[cfg(test)]
mod examples_tests;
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
        plan,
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
    plan: &BuildPlan,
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
        ),
    )?;
    if let Some(generated) = session.complete(plan) {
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
    let mut parsed_modules = HashMap::new();
    for id in &plan.order {
        let target = &plan.targets[id.0];
        let module = match &target.input {
            TargetInput::Source { module, .. } => module.clone(),
            TargetInput::Builtin(module) => module.declarations(),
            TargetInput::Declaration(artifact) => {
                let manifest = &artifact.manifest;
                if !manifest.config.target.is_empty() && manifest.config.target != triplet {
                    return Err(format!(
                        "{}: declaration target '{}' does not match '{}'",
                        target.file.display(),
                        manifest.config.target,
                        triplet
                    )
                    .into());
                }
                TargetInput::declaration_module(artifact)
            }
        };
        parsed_modules.insert(id.0, module);
    }
    timing.mark("load");
    let macro_error = mlc_macros::expand(&plan.macro_context(), &mut parsed_modules).err();
    timing.mark("macros");
    let mut host_plan = plan.clone();
    let host_modules = if triplet != mlc_builder::paths::HOST_TRIPLET && macro_error.is_none() {
        host_plan.host_sources()?
    } else {
        parsed_modules.clone()
    };
    let executor = std::rc::Rc::new(mlc_ctfe::Executor::new(
        host_plan,
        host_modules,
        mlc_ctfe::Options {
            cache_root,
            max_time: ctfe_max_time,
            show_output: ctfe_out,
        },
        mlc_ctfe::HostServices {
            output: crate::output::ctfe_output,
            check: |ast| checked(ast).map_err(|error| error.to_string()),
            qualify: |package, plan| names::qualify(package, plan, false),
            library_roots: |triplet, root| {
                super::link::targets::profile(triplet)?.library_roots(root)
            },
            repository: std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
        },
    ));
    let _constant_executor = mlc_core::constant_eval::install(executor.clone());
    timing.mark("ctfe_setup");
    let pipeline = mlc_builder::frontend::Pipeline {
        plan,
        layout: target_layout,
    };
    for id in &plan.order {
        let target = &plan.targets[id.0];
        let module = parsed_modules.remove(&id.0).unwrap();
        session.expanded(id.0, &module)?;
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
        if let Err(mut error) = checked(&ast) {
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
    session.invalidate_ctfe();
    timing.mark("export");
    for (id, ast) in &mut asts {
        let source = matches!(plan.targets[id.0].input, TargetInput::Source { .. });
        if source {
            session.refresh_imports(plan, id.0);
            if !session.analyze(id.0) && !ast.has_globals() {
                session.restore_summary(&mut package, id.0);
                session.replay(plan, id.0);
                continue;
            }
            #[cfg(test)]
            incremental::ANALYZED.with_borrow_mut(|ids| ids.push(id.0));
        } else if !ast.has_globals() {
            continue;
        }
        let mut module_timer = mlc_builder::timing::Timer::new(&plan.targets[id.0].module_name);
        pipeline.analyze(&mut package, ast);
        module_timer.mark("analysis");
        checked(ast)?;
        if source {
            let sources =
                mlc_builder::eir_sources::infer(&mut package, &ast.body, &plan.targets[id.0].file)?;
            session.record_summary(
                id.0,
                artifacts::InterfaceSummary::extract(&package, FileId::from_target(id.0), sources)?,
            );
        }
    }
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
    .emit(&mut package, asts, &mut session, &mut timing)?;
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

fn checked(ast: &AbstractSyntaxTree) -> Result<(), Report> {
    if !ast.config.is_poisoned() && ast.config.warning_handle().warnings.is_empty() {
        return Ok(());
    }
    let file = &ast.config.error_handle().file;
    let source: std::sync::Arc<str> = std::fs::read_to_string(file).unwrap_or_default().into();
    for info in &ast.config.warning_handle().warnings {
        crate::output::diagnostic(Diagnostic::warning(info.warning.to_string()).at(
            file.clone(),
            source.clone(),
            info.span.start..info.span.end,
        ));
    }
    if ast.config.is_poisoned() {
        Err(Report::new(ast.config.error_handle().diagnostics(source)))
    } else {
        Ok(())
    }
}
