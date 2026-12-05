//! Host-native constant execution through shared libraries and workers.
mod cache;
mod layout;
mod source;
mod worker;

use layout::Layout;
use source::{Bindings, expression, source, syntax_name, type_source};
pub use worker::worker;
use worker::{read_worker_result, worker_path};
mod platform;
mod reachable;
use mlc_builder::plan::BuildPlan;
use mlc_codegen::{IrGenerator, func::SymbolIr, instruction::IrValue};
use mlc_core::{
    ast::{
        self, AbstractSyntaxTree, TypeIndex,
        config::{Config, FileId, TargetLayout},
        expression::{ConstValue, Expression, FuncCall, InitialList},
        symbols::{EnumBool, PackageSymbolTable, Resolution},
        types::{CompileType, TypeLookup, base_type::DataType},
    },
    diagnostic::{
        error::ErrorHandle,
        warning::{Warning, WarningHandle},
    },
};
use mlc_syntax::parser::out::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::HashMap,
    path::{Path, PathBuf},
    process::Command,
};

pub const WORKER_ARGUMENT: &str = "__mlc_ctfe_worker";

pub struct Options {
    pub target: String,
    pub layout: TargetLayout,
    pub cache_root: PathBuf,
    pub max_time: std::time::Duration,
    pub release_build: bool,
    pub show_output: bool,
}

/// Integration points owned by the embedding compiler and its CLI.
pub struct HostServices {
    pub output: fn(&[u8]),
    pub check: fn(&AbstractSyntaxTree) -> Result<(), String>,
    pub qualify: fn(&mut PackageSymbolTable, &BuildPlan) -> Result<(), String>,
    pub library_roots: fn(&str, &Path) -> Result<Vec<PathBuf>, String>,
    pub repository: &'static Path,
}

pub struct Executor {
    services: HostServices,
    plan: BuildPlan,
    modules: HashMap<usize, TempModule>,
    target: String,
    layout: ast::config::TargetLayout,
    cache_root: PathBuf,
    max_time: std::time::Duration,
    release_build: bool,
    show_output: bool,
    temp_ast_hash: OnceCell<Result<String, String>>,
    compiler_hash: OnceCell<Result<String, String>>,
    running: Cell<bool>,
    cache: RefCell<HashMap<String, Value>>,
}
impl Executor {
    pub fn new(
        plan: BuildPlan,
        modules: HashMap<usize, TempModule>,
        options: Options,
        services: HostServices,
    ) -> Self {
        Self {
            plan,
            modules,
            services,
            target: options.target,
            layout: options.layout,
            cache_root: options.cache_root,
            max_time: options.max_time,
            release_build: options.release_build,
            show_output: options.show_output,
            temp_ast_hash: OnceCell::new(),
            compiler_hash: OnceCell::new(),
            running: Cell::new(false),
            cache: RefCell::new(HashMap::new()),
        }
    }
    fn cache_entry(
        &self,
        owner: usize,
        source: &str,
        expected: &Layout,
        library: &str,
    ) -> Result<cache::Entry, String> {
        let temp_ast_hash = self
            .temp_ast_hash
            .get_or_init(|| {
                let modules: Vec<_> = self
                    .plan
                    .order
                    .iter()
                    .map(|id| (&self.plan.targets[id.0].module_name, &self.modules[&id.0]))
                    .collect();
                // Ordinary helper bodies affect the result and call policy.
                mlc_builder::artifacts::semantic_hash(&modules)
            })
            .as_ref()
            .map_err(Clone::clone)?
            .clone();
        let compiler_hash = self
            .compiler_hash
            .get_or_init(|| {
                std::env::current_exe()
                    .map_err(|e| e.to_string())
                    .and_then(|file| {
                        std::fs::read(file)
                            .map(|bytes| mlc_builder::artifacts::content_hash(&bytes))
                            .map_err(|e| e.to_string())
                    })
            })
            .as_ref()
            .map_err(Clone::clone)?
            .clone();
        let call_hash = mlc_builder::artifacts::semantic_hash(&(
            &self.plan.targets[owner].module_name,
            source,
        ))?;
        let fingerprint = cache::Fingerprint {
            version: 3,
            compiler_build: mlc_manifest::BUILD_NUMBER,
            compiler_hash,
            temp_ast_hash,
            call_hash,
            layout_hash: mlc_builder::artifacts::semantic_hash(expected)?,
            host: mlc_builder::paths::HOST_TRIPLET.into(),
            target: self.target.clone(),
            ptr_size: self.layout.ptr_size,
            ptr_align: self.layout.ptr_align,
            optimization: if self.release_build {
                "O3-release"
            } else {
                "O3-debug"
            }
            .into(),
            library_file: library.into(),
        };
        Ok(cache::Entry::new(&self.cache_root, fingerprint))
    }
    fn execute(
        &self,
        owner: usize,
        source: String,
        expected: &Layout,
        precondition: bool,
    ) -> Result<Value, String> {
        let host = mlc_builder::paths::HOST_TRIPLET;
        let platform = platform::HostOs::current()?;
        let entry = self.cache_entry(owner, &source, expected, &platform.library())?;
        if let Some((value, output)) = entry.load() {
            if self.show_output {
                (self.services.output)(&output);
            }
            return Ok(value);
        }
        let compiler =
            mlc_builder::llvm::IrCompiler::with_o3(host).map_err(|error| error.to_string())?;
        let host_layout = compiler.target_layout();
        let lexed = mlc_syntax::lexer::tokenize(&source).map_err(|e| e.message())?;
        let (wrapper, errors) = mlc_syntax::parser::parse(&lexed.tokens, source.len());
        if !errors.is_empty() {
            return Err(format!("Cannot construct constant entry: {errors:?}"));
        }
        let mut package = PackageSymbolTable::new();
        package.ctfe_worker = true;
        let mut asts = Vec::new();
        let mut needed = std::collections::HashSet::new();
        if precondition {
            let mut pending = vec![mlc_builder::plan::TargetIndex(owner)];
            while let Some(id) = pending.pop() {
                if needed.insert(id) {
                    let target = &self.plan.targets[id.0];
                    pending.extend(target.requires.iter().chain(&target.reexports).copied());
                }
            }
        }
        for id in &self.plan.order {
            if precondition && !needed.contains(id) {
                continue;
            }
            let target = &self.plan.targets[id.0];
            let mut module = self.modules[&id.0].clone();
            if id.0 == owner {
                module.extend(wrapper.clone().unwrap());
            }
            let file = target.file.to_string_lossy().into_owned();
            let mut config = Config::new(
                FileId::new(id.0),
                vec![],
                target.module_name.clone(),
                file.clone(),
                ErrorHandle::new(file.clone()),
                WarningHandle::new(file),
            );
            config.set_target_layout(host_layout);
            config.ctfe_worker = true;
            config.release_build = self.release_build;
            if target.module_name == "std::builtin" {
                config.builtin_module = Some(ast::builtins::BuiltinModule::Builtin);
            }
            if let mlc_builder::plan::TargetInput::Builtin(module) = target.input {
                config.builtin_module = Some(module);
            }
            package.set_imports(
                FileId::new(id.0),
                self.plan
                    .visible_imports(*id)
                    .into_iter()
                    .map(|id| FileId::new(id.0)),
            );
            let mut ast = AbstractSyntaxTree::new(config, module);
            ast.export(&mut package);
            if ast.config.is_poisoned() {
                (self.services.check)(&ast)?;
            }
            asts.push(ast);
        }
        for ast in &mut asts {
            ast.analysis(&mut package);
            if ast.config.is_poisoned() {
                (self.services.check)(ast)?;
            }
        }
        let wrapper_index = package
            .file(FileId::new(owner))
            .unwrap()
            .functions
            .get_by_name(&"__mlc_ctfe_value".to_string())
            .ok_or("Missing constant wrapper")?;
        let host_type = package
            .get_function(wrapper_index, false)
            .ret_type
            .ok_or("Constant evaluation needs a return value")?;
        if &Layout::of(host_type, &package)? != expected {
            return Err(
                "Host and target constant result layouts differ; this result cannot be embedded"
                    .into(),
            );
        }
        // The generated bridge calls this function outside the analyzed AST.
        package
            .file_mut(FileId::new(owner))
            .unwrap()
            .functions
            .get_mut(wrapper_index)
            .exported = true;
        let asts = mlc_optimizer::Optimizer::new(mlc_optimizer::OptimizeConfig::enabled())
            .optimize_all(asts, &mut package);
        (self.services.qualify)(&mut package, &self.plan)?;
        let abi = package
            .get_function(wrapper_index, false)
            .llvm_func(&package)
            .map_err(|e| e.to_string())?;
        let mut generator = IrGenerator::with_config(
            host.into(),
            mlc_codegen::CodegenConfig {
                debug_info: false,
                optimized: true,
            },
        );
        for function in reachable::collect(wrapper_index, asts, &package)? {
            generator.generate(&package, function);
        }
        let mut ir = generator.finish().map_err(|e| format!("{e:?}"))?;
        let name = IrValue::Global(abi.name().into());
        ir.push_str(&format!(
            "\n@__mlc_ctfe_output_callback = internal global ptr null\n\
             define internal void @__mlc_ctfe_output(ptr %text, i64 %len, i32 %newline) {{\nentry:\n\
             %callback = load ptr, ptr @__mlc_ctfe_output_callback\n\
             call void %callback(ptr %text, i64 %len, i32 %newline)\nret void\n}}\n\
             define {}void @__mlc_ctfe_entry(ptr %out, ptr %callback) {{\nentry:\n\
             store ptr %callback, ptr @__mlc_ctfe_output_callback\n",
            platform.export_attribute()
        ));
        if !abi.result().hidden.is_empty() {
            ir.push_str(&format!("  call void {name}(ptr %out)\n"));
        } else {
            let ty = &abi.result().ty;
            ir.push_str(&format!(
                "  %value = call {ty} {name}()\n  store {ty} %value, ptr %out, align 1\n"
            ));
        }
        ir.push_str("  ret void\n}\n");
        let directory = entry.staging()?;
        let object = directory.path().join(platform.object());
        let library = directory.path().join(platform.library());
        compiler.emit_o3(ir, &object).map_err(|e| e.to_string())?;
        let current = std::env::current_exe().map_err(|e| e.to_string())?;
        let worker = worker_path(&current)?;
        let root = worker
            .parent()
            .ok_or("CTFE worker has no parent directory")?;
        platform.link(root, &object, &library, host, &self.services)?;
        let schema = directory
            .path()
            .join("layout")
            .with_extension(mlc_manifest::JSON_EXTENSION);
        let result = directory
            .path()
            .join("result")
            .with_extension(mlc_manifest::JSON_EXTENSION);
        let transcript = directory
            .path()
            .join("worker")
            .with_extension(mlc_manifest::LOG_EXTENSION);
        let error_transcript = directory.path().join("worker.err");
        std::fs::write(
            &schema,
            serde_json::to_vec(expected).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        let started = std::time::Instant::now();
        let value = read_worker_result(&result, || {
            if started.elapsed() >= self.max_time {
                return Err(format!(
                    "CTFE execution exceeded MaxTime ({:.3}s)",
                    self.max_time.as_secs_f64()
                ));
            }
            let sink = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&transcript)
                .map_err(|e| e.to_string())?;
            let stderr = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&error_transcript)
                .map_err(|e| e.to_string())?;
            let mut child = Command::new(&worker)
                .arg(WORKER_ARGUMENT)
                .arg(&library)
                .arg(&schema)
                .arg(&result)
                .stdin(std::process::Stdio::null())
                .stdout(sink)
                .stderr(stderr)
                .spawn()
                .map_err(|e| format!("Cannot launch {}: {e}", worker.display()))?;
            loop {
                if child.try_wait().map_err(|e| e.to_string())?.is_some() {
                    break;
                }
                if started.elapsed() >= self.max_time {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "CTFE execution exceeded MaxTime ({:.3}s)",
                        self.max_time.as_secs_f64()
                    ));
                }
                std::thread::sleep(
                    std::time::Duration::from_millis(5)
                        .min(self.max_time.saturating_sub(started.elapsed())),
                );
            }
            let status = child.wait().map_err(|e| e.to_string())?;
            if !status.success() {
                let reason = std::fs::read(&error_transcript)
                    .ok()
                    .map(|bytes| {
                        String::from_utf8_lossy(&bytes[..bytes.len().min(64 * 1024)]).into_owned()
                    })
                    .unwrap_or_default();
                return Err(format!(
                    "Constant worker failed ({status}){}",
                    if reason.is_empty() {
                        String::new()
                    } else {
                        format!(":\n{reason}")
                    }
                ));
            }
            Ok(())
        })
        .and_then(|value| {
            entry.publish(directory.path(), &platform.object())?;
            Ok(value)
        });
        if self.show_output || value.is_err() {
            use std::io::Read;
            if let Ok(file) = std::fs::File::open(&transcript) {
                let mut output = Vec::new();
                if file.take(64 * 1024).read_to_end(&mut output).is_ok() && !output.is_empty() {
                    (self.services.output)(&output);
                }
            }
        }
        value
    }
}
impl mlc_core::constant_eval::Executor for Executor {
    fn evaluate(
        &self,
        call: &FuncCall,
        symbols: &dyn Resolution,
        config: &mut Config,
        span: Span,
    ) -> Result<Option<Expression>, String> {
        if self.running.replace(true) {
            return Ok(None);
        }
        struct Reset<'a>(&'a Cell<bool>);
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                self.0.set(false);
            }
        }
        let _reset = Reset(&self.running);
        let EnumBool::False(index) = call.func else {
            return Ok(None);
        };
        let function = symbols.get_function_regular(index);
        let Some(result_type) = function.ret_type else {
            return Ok(None);
        };
        let layout = Layout::of(result_type, symbols)?;
        if layout.pointers() {
            config.submit_warning(Warning::ConstantPointer, span);
        }
        if self.target != mlc_builder::paths::HOST_TRIPLET {
            config.submit_warning(
                Warning::ConstantTarget {
                    host: mlc_builder::paths::HOST_TRIPLET.into(),
                    target: self.target.clone(),
                },
                span,
            );
        }
        let mut bindings = Bindings::default();
        let arguments = call
            .args
            .iter()
            .map(|a| source(a, symbols, &mut bindings))
            .collect::<Result<Vec<_>, _>>()?;
        let returns = type_source(result_type, symbols);
        let source = format!(
            "func __mlc_ctfe_value()->{returns} {{{}return {}({});}}",
            bindings.statements.join(""),
            syntax_name(&function.name),
            arguments.join(",")
        );
        let key = format!("{}:{source}", index.file_id().index());
        let cached = self.cache.borrow().get(&key).cloned();
        let value = if let Some(value) = cached {
            value
        } else {
            let value = self.execute(
                index.file_id().index(),
                source,
                &layout,
                config.evaluating_precondition,
            )?;
            self.cache.borrow_mut().insert(key, value.clone());
            value
        };
        Ok(Some(expression(result_type, &value, symbols)?))
    }
}
