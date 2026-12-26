//! Host-native constant execution. No target objects enter the host linker.
mod bridge;
mod cache;
mod contract;
pub mod driver_bridge;
mod engine;
pub use engine::{Execution, ExecutionEngine, HostCall};
mod host;
mod layout;
mod lazy;
pub use lazy::LazyExecutor;
mod platform;
mod source;
mod worker;
use layout::Layout;
use mlc_builder::{
    paths::HOST_TRIPLET as HOST,
    plan::{BuildPlan, TargetIndex, TargetInput},
};
use mlc_codegen::{IrGenerator, func::SymbolIr, instruction::IrValue};
use mlc_semantic::ast::{
    self, AbstractSyntaxTree, TypeIndex,
    config::Config,
    operand::ConstValue,
    symbols::{PackageSymbolTable, SymbolLookup},
    types::{CompileType, TypeLookup, base_type::DataType},
};
use mlc_semantic::constant_eval::CtfeInstance;
use mlc_syntax::parser::out::*;
use serde::{Deserialize, Serialize};
mod result;
use result::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    thread::ThreadId,
};
pub use worker::worker;

pub const WORKER_ARGUMENT: &str = "__mlc_ctfe_worker";
/// Invalidate enclosing snapshots that can bypass host object loading entirely.
pub const HOST_ABI: &str = "binary-sink-v1";

/// The specialization selects host code. Only the value arguments vary between
/// invocations of that code. Check the caller's signature even for cached results.
struct Invocation<'a> {
    owner: usize,
    name: &'a str,
    instance: Option<&'a CtfeInstance>,
    signature: contract::Signature,
    values: &'a [ast::linear::ConstantData],
}

#[derive(Clone)]
pub struct Options {
    pub cache_root: PathBuf,
    pub max_time: std::time::Duration,
    pub show_output: bool,
}

#[derive(Clone, Copy)]
pub struct HostServices {
    pub output: fn(&[u8]),
    pub check: fn(&AbstractSyntaxTree) -> Result<(), String>,
    pub qualify: fn(&mut PackageSymbolTable, &BuildPlan) -> Result<(), String>,
    pub library_roots: fn(&str, &Path) -> Result<Vec<PathBuf>, String>,
    pub repository: &'static Path,
}

pub struct Executor {
    driver: Option<String>,
    services: HostServices,
    plan: Arc<BuildPlan>,
    modules: HashMap<usize, TempModule>,
    engine: ExecutionEngine<Value>,
    dependencies: Mutex<BTreeMap<usize, BTreeSet<usize>>>,
    orders: Vec<OnceLock<Vec<TargetIndex>>>,
    fingerprints: Vec<OnceLock<Result<String, String>>>,
    compiler_hash: OnceLock<Result<String, String>>,
    active: Mutex<std::collections::HashSet<(ThreadId, usize)>>,
}
impl Executor {
    pub fn new(
        plan: BuildPlan,
        modules: HashMap<usize, TempModule>,
        options: Options,
        services: HostServices,
    ) -> Self {
        Self::from_plan(Arc::new(plan), modules, options, services)
    }

    fn from_plan(
        plan: Arc<BuildPlan>,
        modules: HashMap<usize, TempModule>,
        options: Options,
        services: HostServices,
    ) -> Self {
        Self {
            driver: None,
            orders: plan.targets.iter().map(|_| OnceLock::new()).collect(),
            fingerprints: plan.targets.iter().map(|_| OnceLock::new()).collect(),
            plan,
            modules,
            engine: ExecutionEngine::new(options, services.output),
            services,
            dependencies: Mutex::default(),
            compiler_hash: OnceLock::new(),
            active: Mutex::default(),
        }
    }

    pub fn take_dependencies(&self) -> BTreeMap<usize, BTreeSet<usize>> {
        std::mem::take(&mut *self.dependencies.lock().unwrap())
    }
    fn order(&self, owner: usize) -> &[TargetIndex] {
        self.orders[owner].get_or_init(|| self.plan.dependency_order(TargetIndex(owner)))
    }

    fn execute(&self, request: Invocation<'_>) -> Result<Arc<Execution<Value>>, String> {
        let key = self.key(request.owner, request.instance)?;
        let library = self.engine.library(&key)?;
        let entry = self.entry(&request, &key, &library)?;
        let args = entry.pack(request.values)?;
        let identity = mlc_builder::artifacts::semantic_hash(&(
            &self.plan.targets[request.owner].module_name,
            request.name,
            request.instance,
        ))?;
        self.engine.execute(
            HostCall {
                library: &library,
                entry: &entry.symbol,
                identity: &identity,
                implementation: &key,
                args: &args,
                scratch: entry.result.size(),
            },
            |bytes| {
                Ok(entry
                    .result
                    .decode(bytes)
                    .filter(|value| request.signature.validate_result(value).is_ok()))
            },
        )
    }
}
impl mlc_semantic::constant_eval::Executor<mlc_semantic::ast::linear::CompilerModel> for Executor {
    fn ctfe_call(
        &self,
        call: mlc_semantic::constant_eval::CtfeCall<'_>,
        symbols: &dyn SymbolLookup,
        config: &mut Config,
    ) -> Result<Option<mlc_semantic::ast::linear::ConstantData>, String> {
        let owner = call.function.file_id().target_index();
        let caller = config.file_id().target_index();
        let active_key = (std::thread::current().id(), owner);
        if !self.active.lock().unwrap().insert(active_key) {
            return Err("Cyclic CTFE module dependency".into());
        }
        struct Guard<'a>(
            &'a Mutex<std::collections::HashSet<(ThreadId, usize)>>,
            (ThreadId, usize),
        );
        impl Drop for Guard<'_> {
            fn drop(&mut self) {
                self.0.lock().unwrap().remove(&self.1);
            }
        }
        let _guard = Guard(&self.active, active_key);
        self.dependencies
            .lock()
            .unwrap()
            .entry(caller)
            .or_default()
            .extend(self.order(owner).iter().map(|id| id.0));
        let instance = call.instance(symbols)?;
        let name = instance.as_ref().map_or(call.name, |i| i.name.as_str());
        let signature =
            contract::Signature::of(symbols.get_function_regular(call.function), symbols)?;
        let result = self.execute(Invocation {
            owner,
            name: name.rsplit("::").next().unwrap(),
            instance: instance.as_ref(),
            signature,
            values: call.arguments,
        })?;

        Ok(Some(source::constant_data(
            call.result_type,
            &result.value,
            symbols,
        )?))
    }
}
