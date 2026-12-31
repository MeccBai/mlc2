//! Workers own their instructions. Only the ordered commit mutates module state.
use super::{
    Function, IrGenerator, PackageSymbolTable,
    error::GenerationErrorHandle,
    function::{FunctionGenerator, GeneratedFunction, LoweredFunction},
    memory::StringPool,
};
use rayon::prelude::*;
use std::collections::HashSet;

pub(super) fn name<'a>(func: &Function, package: &'a PackageSymbolTable) -> &'a str {
    match func {
        Function::Func(f) => &package.get_function(f.symbol, false).name,
        Function::Interface(f) => &package.get_interface(f.symbol, false).name,
    }
}

fn lower(
    func: &Function,
    package: &PackageSymbolTable,
    debug: bool,
    strings: &StringPool,
) -> LoweredFunction {
    let body = func
        .elir()
        .unwrap_or_else(|error| crate::error::fail(&error.to_string()));
    FunctionGenerator::lower(func, body, package, debug, strings)
}

fn worker<T>(task: &str, work: impl FnOnce() -> T) -> Result<T, GenerationErrorHandle> {
    let mut errors = GenerationErrorHandle::default();
    errors.collect(task, work).ok_or(errors)
}

impl IrGenerator {
    /// Reuse the active build pool, keeping only a bounded window of lowered
    /// instructions alive. Both indexed parallel maps preserve input order.
    pub fn generate_module_bodies(
        &mut self,
        package: &PackageSymbolTable,
        functions: impl IntoIterator<Item = Function>,
        dll: bool,
    ) {
        let mut functions = functions.into_iter();
        let workers = mlc_instance::parallelism(functions.size_hint().1.unwrap_or(usize::MAX));
        if workers == 1 {
            for func in functions {
                self.generate_module_body(package, func, dll);
            }
            return;
        }
        let debug = self.debug.is_some();
        loop {
            let jobs: Vec<_> = functions.by_ref().take(2 * workers).collect();
            if jobs.len() < 2 {
                for func in jobs {
                    self.generate_module_body(package, func, dll);
                }
                break;
            }
            let lowered: Vec<_> = jobs
                .into_par_iter()
                .map(|func| {
                    let result = worker(name(&func, package), || {
                        let strings = StringPool::default();
                        let body = lower(&func, package, debug, &strings);
                        (body, strings.drain_literals())
                    });
                    (func, result)
                })
                .collect();
            // Assign literal IDs in source order before any worker renders text.
            let linked: Vec<_> = lowered
                .into_iter()
                .map(|(func, result)| {
                    (
                        func,
                        result.map(|(body, literals)| (body, self.strings.intern(literals))),
                    )
                })
                .collect();
            let rendered: Vec<_> = linked
                .into_par_iter()
                .map(|(func, result)| {
                    let result = result.and_then(|(mut body, names)| {
                        worker(name(&func, package), || {
                            body.relocate_strings(names);
                            render(package, &func, body, dll)
                        })
                    });
                    (func, result)
                })
                .collect();
            for (func, result) in rendered {
                match result {
                    Ok(body) => {
                        self.collect(name(&func, package), |module| {
                            module.commit(package, &func, body)
                        });
                    }
                    Err(errors) => self.errors.append(errors),
                };
            }
        }
    }

    pub fn generate_module_body(
        &mut self,
        package: &PackageSymbolTable,
        func: Function,
        dll: bool,
    ) {
        self.collect(name(&func, package), |module| {
            let body = lower(&func, package, module.debug.is_some(), &module.strings);
            module.commit(package, &func, render(package, &func, body, dll));
        });
    }

    fn commit(&mut self, package: &PackageSymbolTable, func: &Function, body: RenderedBody) {
        let RenderedBody {
            abi,
            source_debug,
            generated,
        } = body;
        if !self.remember_symbol(format!("definition::{}", abi.name())) {
            return;
        }
        if let Ok(body) = func.elir() {
            self.declare_body_dependencies(body, package);
        }
        self.add_resources(&generated.resources, &generated.intrinsics, package);
        let mut visited = HashSet::new();
        if let Some(ty) = abi.result().source {
            self.ensure_type(ty, package, &mut visited);
        }
        for mapping in abi.params() {
            self.ensure_type(mapping.source, package, &mut visited);
        }
        for variable in generated.variables.variables() {
            self.ensure_type(variable.ty, package, &mut visited);
        }
        for call in &generated.calls {
            if let Some(ty) = call.result().source {
                self.ensure_type(ty, package, &mut visited);
            }
            for mapping in call.params() {
                self.ensure_type(mapping.source, package, &mut visited);
            }
            self.add_declaration(call);
        }
        let ir = match &mut self.debug {
            Some(debug) if source_debug => debug.function(
                func,
                &generated.name,
                &generated.ir,
                &generated.locations,
                &generated.debug_events,
                package,
            ),
            _ => generated.ir,
        };
        self.bodies.push(ir);
        if !generated.debug_helpers.is_empty() {
            self.bodies.push(generated.debug_helpers);
        }
    }
}

struct RenderedBody {
    abi: super::func::LlvmFunc,
    source_debug: bool,
    generated: GeneratedFunction,
}

fn render(
    package: &PackageSymbolTable,
    func: &Function,
    body: LoweredFunction,
    dll: bool,
) -> RenderedBody {
    // Only source definitions in the DLL's own modules can be DLL exports.
    let export = dll
        && match func {
            Function::Func(f) => package.get_function(f.symbol, false).exported,
            Function::Interface(f) => package.get_interface(f.symbol, false).exported,
        };
    let source_debug = body.debug;
    let (abi, generated) = body.render_definition(export);
    RenderedBody {
        abi,
        source_debug,
        generated,
    }
}
