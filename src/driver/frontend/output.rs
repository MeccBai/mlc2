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

pub(super) struct Module {
    id: TargetIndex,
    config: CodegenConfig,
    functions: Vec<Function>,
    reused: Option<String>,
}

enum Prepared {
    External(TargetIndex, Option<String>),
    Source {
        module: Module,
        initializer: String,
        helpers: Vec<Function>,
    },
}

impl Module {
    pub(super) fn entry(
        id: TargetIndex,
        functions: &[Function],
        package: &PackageSymbolTable,
    ) -> Result<Option<(String, LlvmType)>, Report> {
        let mut entry = None;
        let main = package
            .config(FileId::from_target(id.0))
            .unwrap()
            .symbol_name("main");
        for function in functions {
            let Function::Func(body) = function else {
                continue;
            };
            let symbol = package.get_function(body.symbol, false);
            if symbol.constant || (symbol.name != "main" && symbol.name != main) {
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

        Ok(entry)
    }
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
            safe,
            ..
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
        timing.mark("globals");
        let prepared = self.prepare(package, asts, session);
        // Indexed collection preserves plan order for startup, helpers and
        // diagnostics. Only one module can contribute the executable entry.
        let mut init_names = vec![None; plan.targets.len()];
        let mut pending = Vec::with_capacity(prepared.len());
        let mut global_inits = Vec::with_capacity(prepared.len());
        let mut initializers = Vec::new();
        let mut helpers = Vec::new();
        let mut entry = None;
        for item in prepared {
            let (module, initializer, generated) = match item {
                Prepared::External(id, init) => {
                    init_names[id.0] = init;
                    continue;
                }
                Prepared::Source {
                    module,
                    initializer,
                    helpers,
                } => (module, initializer, helpers),
            };
            let id = module.id;
            global_inits.push((id.0, initializer.clone()));
            if id == plan.entry || kind == TargetKind::Shared {
                initializers.push(initializer.clone());
            }
            init_names[id.0] = Some(initializer);
            helpers.extend(generated);
            #[cfg(test)]
            if module.reused.is_none() {
                incremental::LOWERED.with_borrow_mut(|ids| ids.push(id.0));
            }
            if id == plan.entry {
                if module.reused.is_some() {
                    entry = session.entry();
                } else if kind == TargetKind::Bin {
                    entry = Module::entry(id, &module.functions, package)?;
                }
            }
            pending.push(module);
        }
        timing.mark("module_prepare");
        let mut instances: Vec<_> = keys.into_iter()
            .filter(|key| !matches!(key, Callable::Function(id) if package.get_function(*id, false).constant))
            .collect();
        instances.sort_by_cached_key(|key| match key {
            Callable::Function(id) => package.get_function(*id, false).name.clone(),
            Callable::Interface(id) => package.get_interface(*id, false).name.clone(),
        });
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
            let init_name = init_names[id.0].as_ref().unwrap();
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
                .filter_map(|dependency| init_names[dependency.0].clone())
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

        let (supplement, entry_return) = startup::finish_supplement(
            ir,
            kind,
            entry.clone(),
            &initializers,
            has_instances,
            plan.targets
                .iter()
                .any(|t| {
                    matches!(
                        t.input,
                        TargetInput::Builtin(mlc_semantic::ast::builtins::BuiltinModule::Env)
                    )
                })
                .then_some(triplet),
        )?;
        timing.mark("instance_ir");
        let generated = Generated {
            ir_ready: mlc_builder::timing::Timer::new("build"),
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

    fn prepare(
        self,
        package: &PackageSymbolTable,
        asts: Vec<(TargetIndex, AbstractSyntaxTree)>,
        session: &mut incremental::Session,
    ) -> Vec<Prepared> {
        let Self {
            plan,
            codegen,
            module_configs,
            ..
        } = self;
        // Cache mutations stay on the caller. Workers only consult immutable
        // helper names and own the AST and cached IR for one target each.
        let reused: Vec<_> = asts
            .iter()
            .map(|(id, ast)| {
                if !matches!(plan.targets[id.0].input, TargetInput::Source { .. }) {
                    return None;
                }
                let reused = session.reuse(id.0);
                if session.analyze(id.0)
                    || !package
                        .file(ast.config.file_id())
                        .unwrap()
                        .globals
                        .is_empty()
                {
                    session.record(id.0, ast);
                }
                reused
            })
            .collect();
        let prepare = |((id, ast), reused): ((TargetIndex, AbstractSyntaxTree), Option<String>)| {
            let target = &plan.targets[id.0];
            let initializer = match &target.input {
                TargetInput::Source { .. } => {
                    mlc_semantic::ast::symbol_name::SymbolName::module_initializer(
                        &target.module_name,
                    )
                }
                // Shared libraries run their own startup via llvm.global_ctors.
                TargetInput::Declaration(artifact) if !artifact.shared => {
                    return Prepared::External(id, artifact.manifest.config.global_init.clone());
                }
                _ => return Prepared::External(id, None),
            };
            // Keep pre-optimization edges even for reused IR: a fresh instance
            // request may have made us analyze that module again.
            let mut functions = ast.body;
            functions.retain(|f| {
                !mlc_builder::elir::is_instance(package, f)
                    && !matches!(f, Function::Func(body) if package.get_function(body.symbol, false).constant)
            });
            let helpers = functions
                .extract_if(.., |f| match f {
                    Function::Func(body) => {
                        session.is_helper(id.0, &package.get_function(body.symbol, false).name)
                    }
                    Function::Interface(_) => false,
                })
                .collect();
            let module = Module {
                id,
                config: module_configs.get(&id.0).copied().unwrap_or(codegen),
                functions,
                reused,
            };
            Prepared::Source {
                module,
                initializer,
                helpers,
            }
        };
        if mlc_instance::parallelism(asts.len()) > 1 {
            asts.into_par_iter().zip_eq(reused).map(prepare).collect()
        } else {
            asts.into_iter().zip(reused).map(prepare).collect()
        }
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
