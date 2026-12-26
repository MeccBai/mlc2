use super::*;
use mlc_builder::{plan::TargetIndex, project::SafeConfig, timing::Timer};
use mlc_codegen::{CodegenConfig, IrGenerator, func::SymbolIr};
use mlc_semantic::ast::{Function, linear::Callable};
use rayon::prelude::*;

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
        keys: std::collections::HashSet<Callable>,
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
            mlc_builder::elir::prepare_globals(package, FileId::from_target(id.0), safe);
        }
        let package = &*package;
        let mut pending = vec![];
        let mut initializers = vec![];
        let mut global_inits = vec![];
        let init_names: std::collections::HashMap<_, _> = plan
            .targets
            .iter()
            .filter_map(|target| {
                let name = match &target.input {
                    TargetInput::Source { .. } => Some(
                        mlc_semantic::ast::symbol_name::SymbolName::module_initializer(
                            &target.module_name,
                        ),
                    ),
                    // Shared libraries run their own module startup via llvm.global_ctors.
                    TargetInput::Declaration(manifest) if manifest.shared => None,
                    TargetInput::Declaration(manifest) => {
                        manifest.manifest.config.global_init.clone()
                    }
                    TargetInput::Builtin(_) => None,
                };
                name.map(|name| (target.id, name))
            })
            .collect();
        let mut entry = None;
        let mut instances: Vec<_> = keys.into_iter()
            .filter(|key| !matches!(key, Callable::Function(id) if package.get_function(*id, false).constant))
            .collect();
        instances.sort_by_cached_key(|key| match key {
            Callable::Function(id) => package.get_function(*id, false).name.clone(),
            Callable::Interface(id) => package.get_interface(*id, false).name.clone(),
        });
        timing.mark("globals");
        let mut helpers = Vec::new();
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

            let (mut generated, regular): (Vec<_>, Vec<_>) = ast
                .body
                .into_iter()
                .filter(|f| !mlc_builder::elir::is_instance(package, f))
                .filter(|f| !matches!(f, Function::Func(body) if package.get_function(body.symbol,false).constant))
                .partition(|f| matches!(f, Function::Func(body) if session.is_helper(id.0, &package.get_function(body.symbol, false).name)));
            helpers.append(&mut generated);
            if reused.is_some() {
                if id == plan.entry {
                    entry = session.entry();
                }
                // Instance requests trigger body analysis even when the module IR is cached.
                // Keep its pre-optimization edges to cover calls in the reused object.
                pending.push(Module {
                    id,
                    config: codegen,
                    functions: regular,
                    reused,
                });
                continue;
            }
            #[cfg(test)]
            incremental::LOWERED.with_borrow_mut(|ids| ids.push(id.0));
            if id == plan.entry && kind == TargetKind::Bin {
                let main = ast.config.symbol_name("main");
                for function in &regular {
                    let Function::Func(body) = function else {
                        continue;
                    };
                    let symbol = package.get_function(body.symbol, false);
                    if symbol.name != "main" && symbol.name != main {
                        continue;
                    }
                    let abi = symbol.llvm_func(package).map_err(|e| e.to_string())?;
                    if !symbol.params.is_empty()
                        || abi.is_variadic()
                        || !matches!(abi.result().ty, LlvmType::Void | LlvmType::Int(32))
                    {
                        return Err(
                            "Executable main must have no parameters and return i32 or void".into(),
                        );
                    }
                    entry = Some((abi.name().to_owned(), abi.result().ty.clone()));
                }
            }
            pending.push(Module {
                id,
                config: codegen,
                functions: regular,
                reused,
            });
        }
        let any_instances = !instances.is_empty() || !helpers.is_empty();
        let (ir, has_instances) =
            self.lower_instances(package, &mut pending, instances, helpers)?;
        timing.mark("finalize_elir");
        // Each generator and its string/debug state stay on one worker. The
        // initializer names are already known, even for modules still in flight.
        let emit = |module: Module| -> Result<_, String> {
            let Module {
                id,
                config,
                functions,
                reused,
            } = module;
            if let Some(ir) = reused {
                return Ok((id.0, ir));
            }
            let init_name = &init_names[&id];
            let mut generator = IrGenerator::with_config(triplet.into(), config);
            let dll = kind == TargetKind::Shared
                && triplet.contains("windows")
                && plan.targets[id.0].project_source;
            generator.generate_module_globals(FileId::from_target(id.0), package, dll);
            let file_initializers = generator.global_initializers().to_vec();
            generator.generate_module_bodies(package, functions, dll);
            let mut ir = generator.finish().map_err(|e| format!("{e:?}"))?;
            let dependencies = plan.targets[id.0]
                .requires
                .iter()
                .filter_map(|dependency| init_names.get(dependency).cloned())
                .collect::<Vec<_>>();
            startup::append_initializer(&mut ir, init_name, &dependencies, &file_initializers);
            Ok((id.0, ir))
        };
        let modules = if rayon::current_thread_index().is_some() {
            // An indexed collect keeps both the output order and the first
            // diagnostic independent of which worker finishes first.
            let results: Vec<_> = pending.into_par_iter().map(emit).collect();
            results.into_iter().collect::<Result<Vec<_>, _>>()?
        } else {
            pending
                .into_iter()
                .map(emit)
                .collect::<Result<Vec<_>, _>>()?
        };
        timing.mark("module_ir");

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

    fn lower_instances(
        &self,
        package: &PackageSymbolTable,
        pending: &mut [Module],
        keys: Vec<Callable>,
        helpers: Vec<Function>,
    ) -> Result<(String, bool), Report> {
        let Self {
            plan,
            kind,
            codegen,
            safe,
            ..
        } = *self;
        let any_optimized = codegen.optimized || pending.iter().any(|m| m.config.optimized);
        let mut generator = IrGenerator::with_config(self.triplet.into(), codegen);
        let mut instances: Vec<_> = keys
            .into_iter()
            .map(|key| key.instance(package.file(key.file()).unwrap()).unwrap())
            .chain(helpers)
            .collect();
        // Cached modules retain pre-optimization edges for reachability. All
        // other bodies, including helpers and instances, can prepare together.
        let prepare = |(functions, optimized): (&mut [Function], bool)| {
            mlc_builder::elir::prepare_functions(functions, package, safe, optimized);
        };
        fn bodies(m: &mut Module) -> Option<(&mut [Function], bool)> {
            m.reused
                .is_none()
                .then_some((m.functions.as_mut_slice(), m.config.optimized))
        }
        let extra = (instances.as_mut_slice(), codegen.optimized);
        if rayon::current_thread_index().is_some() {
            pending
                .par_iter_mut()
                .filter_map(bodies)
                .chain(rayon::iter::once(extra))
                .for_each(prepare);
        } else {
            pending
                .iter_mut()
                .filter_map(bodies)
                .chain(std::iter::once(extra))
                .for_each(prepare);
        }
        if any_optimized {
            use mlc_syntax::parser::out::{TempGlobalStmt, TempVisibility};
            let macro_providers = plan.targets.iter().filter_map(|target| {
                let TargetInput::Source { module, .. } = &target.input else {
                    return None;
                };
                module
                    .iter()
                    .any(|(item, _)| match item {
                        TempGlobalStmt::MacroFunc(f) => f.visibility == TempVisibility::Export,
                        TempGlobalStmt::MacroUnit(u) => u.visibility == TempVisibility::Export,
                        _ => false,
                    })
                    .then(|| FileId::from_target(target.id.0))
            });
            let entry_file = (kind == TargetKind::Bin).then(|| FileId::from_target(plan.entry.0));
            let keep = mlc_builder::elir::reachable(
                pending
                    .iter()
                    .flat_map(|m| m.functions.iter().map(move |f| (f, !m.config.optimized)))
                    .chain(instances.iter().map(|f| (f, !codegen.optimized))),
                package,
                entry_file,
                macro_providers,
            );
            for module in pending.iter_mut() {
                module.functions.retain(|f| keep.contains(f));
            }
            instances.retain(|f| keep.contains(f));
        }
        let emitted = !instances.is_empty();
        generator.generate_module_bodies(package, instances, false);
        Ok((generator.finish().map_err(|e| format!("{e:?}"))?, emitted))
    }
}
