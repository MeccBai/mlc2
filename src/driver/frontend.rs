use mlc_core::diagnostic::{Diagnostic, Report};
// Package analysis stays local; only finished IR crosses build worker boundaries.
use mlc_builder::{
    artifacts,
    plan::{BuildPlan, TargetInput},
    project::TargetKind,
};
use mlc_codegen::{
    IrGenerator,
    func::SymbolIr,
    instruction::{IrValue, LlvmType},
};
use mlc_core::{
    ast::{
        AbstractSyntaxTree, Function,
        config::{Config, FileId},
        symbols::PackageSymbolTable,
    },
    diagnostic::{error::ErrorHandle, warning::WarningHandle},
};
use std::collections::HashMap;
#[cfg(test)]
mod enum_tests;
#[cfg(test)]
mod examples_tests;
mod names;
#[cfg(test)]
mod optimization_tests;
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
    pub modules: Vec<(usize, String)>,
    pub supplement: Option<String>,
    pub global_inits: Vec<(usize, String)>,
    pub entry_return: Option<LlvmType>,
}

#[cfg(test)]
pub fn generate(plan: &BuildPlan, triplet: &str, kind: TargetKind) -> Result<Generated, String> {
    generate_with_options(
        plan,
        triplet,
        kind,
        mlc_optimizer::OptimizeConfig::default(),
    )
}

#[cfg(test)]
pub fn generate_with_options(
    plan: &BuildPlan,
    triplet: &str,
    kind: TargetKind,
    optimize: mlc_optimizer::OptimizeConfig,
) -> Result<Generated, String> {
    generate_with_config(
        plan,
        triplet,
        kind,
        optimize,
        mlc_codegen::CodegenConfig::default(),
    )
}

#[cfg(test)]
pub fn generate_with_config(
    plan: &BuildPlan,
    triplet: &str,
    kind: TargetKind,
    optimize: mlc_optimizer::OptimizeConfig,
    codegen: mlc_codegen::CodegenConfig,
) -> Result<Generated, String> {
    generate_with_module_configs(
        plan,
        triplet,
        kind,
        optimize,
        codegen,
        false,
        &HashMap::new(),
        None,
        std::time::Duration::from_secs(3),
        false,
        None,
    )
    .map_err(|report| report.to_string())
}

pub fn generate_with_module_configs(
    plan: &BuildPlan,
    triplet: &str,
    kind: TargetKind,
    optimize: mlc_optimizer::OptimizeConfig,
    codegen: mlc_codegen::CodegenConfig,
    release_build: bool,
    module_configs: &HashMap<usize, (mlc_optimizer::OptimizeConfig, mlc_codegen::CodegenConfig)>,
    cache_root: Option<std::path::PathBuf>,
    ctfe_max_time: std::time::Duration,
    ctfe_out: bool,
    embedded_compiler: Option<&mlc_builder::llvm::IrCompiler>,
) -> Result<Generated, Report> {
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
            TargetInput::Declaration(manifest) => {
                if !manifest.config.target.is_empty() && manifest.config.target != triplet {
                    return Err(format!(
                        "{}: declaration target '{}' does not match '{}'",
                        target.file.display(),
                        manifest.config.target,
                        triplet
                    )
                    .into());
                }
                let artifact = artifacts::load(&target.file)?;
                artifact
                    .templates
                    .map(|bundle| bundle.module)
                    .unwrap_or_else(|| artifact.manifest.symbols.declarations())
            }
        };
        parsed_modules.insert(id.0, module);
    }
    // Expansion can fail partway through a module. Keep the original
    // declarations available for independent semantic diagnostics in that case.
    let original_modules = parsed_modules.clone();
    let macro_error = mlc_macros::expand(&plan.macro_context(), &mut parsed_modules).err();
    if macro_error.is_some() {
        parsed_modules = original_modules;
    }
    let _constant_executor =
        mlc_core::constant_eval::install(std::rc::Rc::new(mlc_ctfe::Executor::new(
            plan.clone(),
            parsed_modules.clone(),
            mlc_ctfe::Options {
                target: triplet.into(),
                layout: target_layout,
                cache_root,
                max_time: ctfe_max_time,
                release_build,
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
        )));
    for id in &plan.order {
        let target = &plan.targets[id.0];
        let module = parsed_modules.remove(&id.0).unwrap();
        let codegen = module_configs
            .get(&id.0)
            .map(|config| config.1)
            .unwrap_or(codegen);
        let file = match &target.input {
            TargetInput::Declaration(manifest)
                if codegen.debug_info && !manifest.config.source_file.is_empty() =>
            {
                manifest.config.source_file.clone()
            }
            _ => target.file.to_string_lossy().into_owned(),
        };
        let mut config = Config::new(
            FileId::new(id.0),
            vec![],
            target.module_name.clone(),
            file.clone(),
            ErrorHandle::new(file.clone()),
            WarningHandle::new(file),
        );
        config.set_target_layout(target_layout);
        config.release_build = release_build;
        if target.module_name == "std::builtin" {
            config.builtin_module = Some(mlc_core::ast::builtins::BuiltinModule::Builtin);
        }
        if let TargetInput::Builtin(module) = target.input {
            config.builtin_module = Some(module);
        }
        config.set_statement_locations(codegen.debug_info);
        if let TargetInput::Source { lines, .. } = &target.input {
            config.set_source_lines(lines.clone());
        } else if codegen.debug_info {
            if let Ok(text) = std::fs::read_to_string(config.current_file()) {
                config.set_source_lines(mlc_syntax::lexer::LineTable::new(&text));
            }
        }
        package.set_imports(
            FileId::new(id.0),
            plan.visible_imports(*id)
                .into_iter()
                .map(|id| FileId::new(id.0)),
        );
        let mut ast = AbstractSyntaxTree::new(config, module);
        ast.export(&mut package);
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
    for (id, ast) in &mut asts {
        if matches!(plan.targets[id.0].input, TargetInput::Source { .. }) {
            ast.analysis(&mut package);
            checked(ast)?;
        }
    }
    let (source_ids, source_asts): (Vec<_>, Vec<_>) = asts
        .into_iter()
        .filter(|(id, _)| matches!(plan.targets[id.0].input, TargetInput::Source { .. }))
        .unzip();
    let optimized = mlc_optimizer::Optimizer::new(optimize).optimize_all_with_configs(
        source_asts,
        &mut package,
        |file| {
            module_configs
                .get(&file.index())
                .map(|config| config.0)
                .unwrap_or(optimize)
        },
    );
    let asts = source_ids.into_iter().zip(optimized);
    names::qualify(&mut package, plan, embedded_compiler.is_some())?;
    let mut modules = vec![];
    let mut initializers = vec![];
    let mut global_inits = vec![];
    let init_names: std::collections::HashMap<_, _> = plan
        .targets
        .iter()
        .filter_map(|target| {
            let name = match &target.input {
                TargetInput::Source { .. } => Some(
                    mlc_core::ast::symbol_name::SymbolName::module_initializer(&target.module_name),
                ),
                TargetInput::Declaration(manifest) => manifest.config.global_init.clone(),
                TargetInput::Builtin(_) => None,
            };
            name.map(|name| (target.id, name))
        })
        .collect();
    let mut entry = None;
    for (id, ast) in asts {
        if !matches!(plan.targets[id.0].input, TargetInput::Source { .. }) {
            continue;
        }
        let codegen = module_configs
            .get(&id.0)
            .map(|config| config.1)
            .unwrap_or(codegen);
        let mut generator = IrGenerator::with_config(triplet.into(), codegen);
        generator.generate_globals(ast.config.file_id(), &package);
        let file_initializers = generator.global_initializers().to_vec();
        for function in ast.body {
            // AST bodies include local instances for standalone generation. In a
            // package build, their definitions belong exclusively to the supplement.
            let is_instance = match &function {
                Function::Func(body) => package
                    .file(body.symbol.file_id())
                    .expect("analyzed file")
                    .function_instances
                    .contains_key(&body.symbol),
                Function::Interface(body) => package
                    .file(body.symbol.file_id())
                    .expect("analyzed file")
                    .interface_instances
                    .contains_key(&body.symbol),
            };
            if is_instance {
                continue;
            }
            if id == plan.entry {
                if let Function::Func(body) = &function {
                    let symbol = package.get_function(body.symbol, false);
                    if kind == TargetKind::Bin
                        && (symbol.name == "main" || symbol.name == ast.config.symbol_name("main"))
                    {
                        let abi = symbol.llvm_func(&package).map_err(|e| e.to_string())?;
                        if !symbol.params.is_empty()
                            || abi.is_variadic()
                            || !matches!(abi.result().ty, LlvmType::Void | LlvmType::Int(32))
                        {
                            return Err(
                                "Executable main must have no parameters and return i32 or void"
                                    .into(),
                            );
                        }
                        entry = Some((abi.name().to_owned(), abi.result().ty.clone()));
                    }
                }
            }
            generator.generate(&package, function);
        }
        let mut ir = generator.finish().map_err(|e| format!("{e:?}"))?;
        let init_name = init_names.get(&id).expect("source initializer");
        let dependencies = plan.targets[id.0]
            .requires
            .iter()
            .filter_map(|dependency| init_names.get(dependency).cloned())
            .collect::<Vec<_>>();
        startup::append_initializer(
            &mut ir,
            init_name,
            &dependencies,
            &file_initializers,
            kind == TargetKind::Shared && id == plan.entry,
        );
        if kind == TargetKind::Shared && triplet.contains("windows") {
            ir = ir
                .lines()
                .map(|line| {
                    if line.starts_with("define ")
                        && !line.starts_with("define internal ")
                        && !line.starts_with("define private ")
                        && !line.starts_with("define dllexport ")
                    {
                        line.replacen("define ", "define dllexport ", 1)
                    } else {
                        line.to_owned()
                    }
                })
                .collect::<Vec<_>>()
                .join("\n")
                + "\n";
        }
        global_inits.push((id.0, init_name.clone()));
        if id == plan.entry || kind == TargetKind::Shared {
            initializers.push(init_name.clone());
        }
        modules.push((id.0, ir));
    }
    let mut supplement = IrGenerator::with_config(triplet.into(), codegen);
    let mut instances = vec![];
    for (_, file) in package.arenas().iter() {
        instances.extend(
            file.function_instances
                .values()
                .cloned()
                .map(Function::Func),
        );
        instances.extend(
            file.interface_instances
                .values()
                .cloned()
                .map(Function::Interface),
        );
    }
    instances.sort_by_key(|function| match function {
        Function::Func(body) => package.get_function(body.symbol, false).name.clone(),
        Function::Interface(body) => package.get_interface(body.symbol, false).name.clone(),
    });
    // A single supplementary object owns all newly instantiated bodies.
    let has_instances = !instances.is_empty();
    for function in instances {
        supplement.generate(&package, function);
    }
    let mut ir = supplement.finish().map_err(|e| format!("{e:?}"))?;
    if kind == TargetKind::Shared && triplet.contains("windows") {
        ir = ir
            .lines()
            .map(|line| {
                if line.starts_with("define ")
                    && !line.starts_with("define internal ")
                    && !line.starts_with("define private ")
                    && !line.starts_with("define dllexport ")
                {
                    line.replacen("define ", "define dllexport ", 1)
                } else {
                    line.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
    }
    let mut extra = has_instances;
    let mut entry_return = None;
    if kind == TargetKind::Bin {
        let (name, result) = entry.ok_or("Executable entry file must define main")?;
        entry_return = Some(if name == "main" {
            result.clone()
        } else {
            LlvmType::Int(32)
        });
        if name != "main" {
            for init in &initializers {
                ir.push_str(&format!(
                    "declare void {}()\n",
                    IrValue::Global(init.clone())
                ));
            }
            ir.push_str(&format!(
                "declare {result} {}()\ndefine i32 @main() {{\nentry:\n",
                IrValue::Global(name.clone())
            ));
            for init in &initializers {
                ir.push_str(&format!(
                    "  call void {}()\n",
                    IrValue::Global(init.clone())
                ));
            }
            if result == LlvmType::Void {
                ir.push_str(&format!(
                    "  call void {}()\n  ret i32 0\n}}\n",
                    IrValue::Global(name)
                ));
            } else {
                ir.push_str(&format!(
                    "  %result = call i32 {}()\n  ret i32 %result\n}}\n",
                    IrValue::Global(name)
                ));
            }
            extra = true;
        } else if !initializers.is_empty() {
            append_startup(&mut ir, &initializers);
            extra = true;
        }
    } else if !initializers.is_empty() {
        if kind == TargetKind::Shared {
            append_startup(&mut ir, &initializers);
            extra = true;
        }
    }
    Ok(Generated {
        modules,
        supplement: extra.then_some(ir),
        global_inits,
        entry_return,
    })
}

fn append_startup(ir: &mut String, initializers: &[String]) {
    for name in initializers {
        ir.push_str(&format!(
            "declare void {}()\n",
            IrValue::Global(name.clone())
        ));
    }
    ir.push_str("@llvm.global_ctors = appending global [1 x { i32, ptr, ptr }] [{ i32, ptr, ptr } { i32 65535, ptr @\".mlc.startup\", ptr null }]\ndefine internal void @\".mlc.startup\"() {\nentry:\n");
    for name in initializers {
        ir.push_str(&format!(
            "  call void {}()\n",
            IrValue::Global(name.clone())
        ));
    }
    ir.push_str("  ret void\n}\n");
}

fn checked(ast: &AbstractSyntaxTree) -> Result<(), Report> {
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
