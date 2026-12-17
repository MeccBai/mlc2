use super::*;
use mlc_builder::{plan::TargetIndex, project::SafeConfig, timing::Timer};
use mlc_codegen::{CodegenConfig, IrGenerator, func::SymbolIr};
use mlc_core::ast::Function;

#[derive(Clone, Copy)]
pub(super) struct OutputPlan<'a> {
    pub plan: &'a BuildPlan,
    pub triplet: &'a str,
    pub kind: TargetKind,
    pub codegen: CodegenConfig,
    pub module_configs: &'a HashMap<usize, CodegenConfig>,
    pub safe: SafeConfig,
}

struct Module {
    id: TargetIndex,
    config: CodegenConfig,
    functions: Vec<Function>,
    reused: Option<String>,
}

pub(super) struct Output {
    pub generated: Generated,
    pub entry: Option<(String, LlvmType)>,
    pub any_instances: bool,
}

impl OutputPlan<'_> {
    pub(super) fn emit(
        self,
        package: &mut PackageSymbolTable,
        asts: Vec<(TargetIndex, AbstractSyntaxTree)>,
        session: &mut incremental::Session,
        timing: &mut Timer<'_>,
    ) -> Result<Output, Report> {
        let Self {
            plan,
            triplet,
            kind,
            codegen,
            module_configs,
            safe,
        } = self;
        for (id, _) in &asts {
            if package
                .file(FileId::from_target(id.0))
                .unwrap()
                .globals
                .is_empty()
            {
                continue;
            }
            mlc_builder::eir::finalize_globals(
                package,
                FileId::from_target(id.0),
                safe,
                &plan.targets[id.0].file,
            )?;
        }
        let mut pending = vec![];
        let mut initializers = vec![];
        let mut global_inits = vec![];
        let init_names: std::collections::HashMap<_, _> = plan
            .targets
            .iter()
            .filter_map(|target| {
                let name = match &target.input {
                    TargetInput::Source { .. } => {
                        Some(mlc_core::ast::symbol_name::SymbolName::module_initializer(
                            &target.module_name,
                        ))
                    }
                    TargetInput::Declaration(manifest) => {
                        manifest.manifest.config.global_init.clone()
                    }
                    TargetInput::Builtin(_) => None,
                };
                name.map(|name| (target.id, name))
            })
            .collect();
        let mut entry = None;
        let mut instances = Vec::new();
        for (_, file) in package.arenas().iter() {
            instances.extend(
                file.function_instances
                    .values()
                    .filter(|f| !package.get_function(f.symbol, false).constant)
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
        timing.mark("globals");
        let any_instances = !instances.is_empty();
        for (id, ast) in asts {
            if !matches!(plan.targets[id.0].input, TargetInput::Source { .. }) {
                continue;
            }
            let codegen = module_configs.get(&id.0).copied().unwrap_or(codegen);
            let reused = session.reuse(id.0);
            if session.analyze(id.0)
                || !package
                    .file(ast.config.file_id())
                    .unwrap()
                    .globals
                    .is_empty()
            {
                session.record(id.0, &ast);
            }
            let init_name = &init_names[&id];
            global_inits.push((id.0, init_name.clone()));
            if id == plan.entry || kind == TargetKind::Shared {
                initializers.push(init_name.clone());
            }

            let regular = ast
                .body
                .into_iter()
                .filter(|f| !mlc_builder::eir::is_instance(package, f))
                .filter(|f| !matches!(f, Function::Func(body) if package.get_function(body.symbol,false).constant));
            if reused.is_some() {
                if id == plan.entry {
                    entry = session.entry();
                }
                // Instance requests trigger body analysis even when the module IR is cached.
                // Keep its pre-optimization edges to cover calls in the reused object.
                pending.push(Module {
                    id,
                    config: codegen,
                    functions: regular.collect(),
                    reused,
                });
                continue;
            }
            #[cfg(test)]
            incremental::LOWERED.with_borrow_mut(|ids| ids.push(id.0));
            let mut finalized = Vec::new();
            for mut function in regular {
                if id == plan.entry {
                    if let Function::Func(body) = &function {
                        let symbol = package.get_function(body.symbol, false);
                        if kind == TargetKind::Bin
                            && (symbol.name == "main"
                                || symbol.name == ast.config.symbol_name("main"))
                        {
                            let abi = symbol.llvm_func(package).map_err(|e| e.to_string())?;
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
                mlc_builder::eir::finalize_function(
                    &mut function,
                    package,
                    safe,
                    codegen.optimized,
                    &plan.targets[id.0].file,
                )?;
                finalized.push(function);
            }

            pending.push(Module {
                id,
                config: codegen,
                functions: finalized,
                reused,
            });
        }
        self.finalize_instances(package, &mut pending, &mut instances)?;
        timing.mark("finalize_eir");
        let mut modules = Vec::new();
        for Module {
            id,
            config,
            functions,
            reused,
        } in pending
        {
            if let Some(ir) = reused {
                modules.push((id.0, ir));
                continue;
            }
            let init_name = &init_names[&id];
            let mut generator = IrGenerator::with_config(triplet.into(), config);
            generator.generate_globals(FileId::from_target(id.0), package);
            let file_initializers = generator.global_initializers().to_vec();
            for function in functions {
                generator.generate_body(package, function);
            }
            let mut ir = generator.finish().map_err(|e| format!("{e:?}"))?;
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
                ir = startup::export_definitions(&ir);
            }
            modules.push((id.0, ir));
        }
        timing.mark("module_ir");
        let mut supplement = IrGenerator::with_config(triplet.into(), codegen);
        instances.sort_by_key(|function| match function {
            Function::Func(body) => package.get_function(body.symbol, false).name.clone(),
            Function::Interface(body) => package.get_interface(body.symbol, false).name.clone(),
        });
        // The remaining instances share one supplementary object.
        let has_instances = !instances.is_empty();
        for function in instances {
            supplement.generate_body(package, function);
        }
        let mut ir = supplement.finish().map_err(|e| format!("{e:?}"))?;
        if kind == TargetKind::Shared && triplet.contains("windows") {
            ir = startup::export_definitions(&ir);
        }
        let (supplement, entry_return) =
            startup::finish_supplement(ir, kind, entry.clone(), &initializers, has_instances)?;
        timing.mark("instance_ir");
        let generated = Generated {
            ctfe: Default::default(),
            summaries: session.summaries(),
            modules,
            supplement,
            global_inits,
            entry_return,
        };
        Ok(Output {
            generated,
            entry,
            any_instances,
        })
    }

    fn finalize_instances(
        &self,
        package: &PackageSymbolTable,
        pending: &mut [Module],
        instances: &mut Vec<Function>,
    ) -> Result<(), Report> {
        let Self {
            plan,
            kind,
            codegen,
            safe,
            ..
        } = *self;
        let any_optimized = codegen.optimized || pending.iter().any(|m| m.config.optimized);
        for function in instances.iter_mut() {
            let file = match &function {
                Function::Func(body) => body.symbol.file_id(),
                Function::Interface(body) => body.symbol.file_id(),
            };
            mlc_builder::eir::finalize_function(
                function,
                package,
                safe,
                codegen.optimized,
                &plan.targets[file.target_index()].file,
            )?;
        }
        if any_optimized {
            let entry_file = (kind == TargetKind::Bin).then(|| FileId::from_target(plan.entry.0));
            let keep = mlc_builder::eir::reachable(
                pending
                    .iter()
                    .flat_map(|m| m.functions.iter().map(move |f| (f, !m.config.optimized)))
                    .chain(instances.iter().map(|f| (f, !codegen.optimized))),
                package,
                entry_file,
            );
            for module in pending.iter_mut() {
                module.functions.retain(|f| keep.contains(f));
            }
            instances.retain(|f| keep.contains(f));
        }

        Ok(())
    }
}
