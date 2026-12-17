//! Host-native constant execution. No target objects enter the host linker.
mod bridge;
mod cache;
mod host;
mod layout;
mod platform;
mod source;
mod worker;
use layout::Layout;
use mlc_builder::{
    paths::HOST_TRIPLET as HOST,
    plan::{BuildPlan, TargetIndex, TargetInput},
};
use mlc_codegen::{IrGenerator, func::SymbolIr, instruction::IrValue};
use mlc_core::ast::{
    self, AbstractSyntaxTree, TypeIndex,
    config::{Config, FileId},
    operand::ConstValue,
    symbols::{PackageSymbolTable, Resolution},
    types::{CompileType, TypeLookup, base_type::DataType},
};
use mlc_syntax::parser::out::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    cell::{OnceCell, RefCell},
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    rc::Rc,
};
pub use worker::worker;

pub const WORKER_ARGUMENT: &str = "__mlc_ctfe_worker";

pub struct Options {
    pub cache_root: PathBuf,
    pub max_time: std::time::Duration,
    pub show_output: bool,
}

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
    root: PathBuf,
    max_time: std::time::Duration,
    show_output: bool,
    dependencies: RefCell<BTreeMap<usize, BTreeSet<usize>>>,
    orders: Vec<OnceCell<Vec<TargetIndex>>>,
    fingerprints: Vec<OnceCell<Result<String, String>>>,
    compiler_hash: OnceCell<Result<String, String>>,
    compiler: OnceCell<Result<mlc_builder::llvm::IrCompiler, String>>,
    active: RefCell<BTreeSet<usize>>,
    objects: RefCell<HashMap<String, Rc<host::Object>>>,
    linked: RefCell<BTreeSet<String>>,
    cache: RefCell<HashMap<String, (Value, Vec<u8>)>>,
}
impl Executor {
    pub fn new(
        plan: BuildPlan,
        modules: HashMap<usize, TempModule>,
        options: Options,
        services: HostServices,
    ) -> Self {
        Self {
            orders: plan.targets.iter().map(|_| OnceCell::new()).collect(),
            fingerprints: plan.targets.iter().map(|_| OnceCell::new()).collect(),
            plan,
            modules,
            services,
            root: options.cache_root.join(HOST),
            max_time: options.max_time,
            show_output: options.show_output,
            dependencies: RefCell::default(),
            compiler_hash: OnceCell::new(),
            compiler: OnceCell::new(),
            active: RefCell::default(),
            objects: RefCell::default(),
            linked: RefCell::default(),
            cache: RefCell::default(),
        }
    }
    fn compiler(&self) -> Result<&mlc_builder::llvm::IrCompiler, String> {
        self.compiler
            .get_or_init(|| mlc_builder::llvm::IrCompiler::with_o3(HOST).map_err(|e| e.to_string()))
            .as_ref()
            .map_err(Clone::clone)
    }
    fn worker(&self) -> Result<PathBuf, String> {
        worker::worker_path(&std::env::current_exe().map_err(|e| e.to_string())?)
    }
    pub fn take_dependencies(&self) -> BTreeMap<usize, BTreeSet<usize>> {
        self.dependencies.take()
    }
    fn order(&self, owner: usize) -> &[TargetIndex] {
        self.orders[owner].get_or_init(|| self.plan.dependency_order(TargetIndex(owner)))
    }

    fn execute(
        &self,
        owner: usize,
        instance: Option<&str>,
        name: &str,
        values: &[ast::linear::ConstantData],
    ) -> Result<(Value, Vec<u8>), String> {
        let mut timing = mlc_builder::timing::Timer::new("ctfe");
        let key = self.key(owner, instance)?;
        timing.mark("fingerprint");
        let library = self
            .root
            .join("modules")
            .join(&key)
            .join(platform::HostOs::current()?.library());
        let entry = self.entry(owner, instance, name, &key, &library)?;
        let args = entry.pack(values)?;
        let call = mlc_builder::artifacts::semantic_hash(&(
            &self.plan.targets[owner].module_name,
            name,
            instance,
            mlc_builder::artifacts::content_hash(&args),
        ))?;
        if let Some(result) = self.cache.borrow().get(&call) {
            timing.mark("hit");
            return Ok(result.clone());
        }
        let cache = cache::ResultCache::new(&self.root, &call, &key, &library);
        let result = if let Some(hit) = cache.load() {
            timing.mark("hit");
            hit
        } else {
            timing.mark("miss");
            let result = worker::execute(
                &self.worker()?,
                &library,
                &entry.symbol,
                &args,
                &entry.result,
                self.max_time,
                self.services.output,
            )?;
            cache.publish(&result.0, &result.1)?;
            result
        };
        self.cache.borrow_mut().insert(call, result.clone());
        Ok(result)
    }
}
impl mlc_core::constant_eval::Executor for Executor {
    fn ctfe_call(
        &self,
        call: mlc_core::constant_eval::CtfeCall<'_>,
        symbols: &dyn Resolution,
        config: &mut Config,
    ) -> Result<Option<mlc_core::ast::linear::ConstantData>, String> {
        let owner = call.function.file_id().target_index();
        let caller = config.file_id().target_index();
        if !self.active.borrow_mut().insert(owner) {
            return Err("Cyclic CTFE module dependency".into());
        }
        struct Guard<'a>(&'a RefCell<BTreeSet<usize>>, usize);
        impl Drop for Guard<'_> {
            fn drop(&mut self) {
                self.0.borrow_mut().remove(&self.1);
            }
        }
        let _guard = Guard(&self.active, owner);
        self.dependencies
            .borrow_mut()
            .entry(caller)
            .or_default()
            .extend(self.order(owner).iter().map(|id| id.0));
        let instance = call.instance_source(symbols)?;
        let name = if instance.is_some() {
            "__mlc_ctfe_value"
        } else {
            call.name.rsplit("::").next().unwrap()
        };
        let (value, output) = self.execute(owner, instance.as_deref(), name, call.arguments)?;
        if self.show_output && !output.is_empty() {
            (self.services.output)(&output)
        }
        Ok(Some(source::constant_data(
            call.result_type,
            &value,
            symbols,
        )?))
    }
}
