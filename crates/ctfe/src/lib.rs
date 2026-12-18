//! Host-native constant execution. No target objects enter the host linker.
mod bridge;
mod cache;
mod contract;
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
    config::Config,
    operand::ConstValue,
    symbols::{PackageSymbolTable, Resolution},
    types::{CompileType, TypeLookup, base_type::DataType},
};
use mlc_core::constant_eval::CtfeInstance;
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

use mlc_core::ast::symbols::active::{Active, Claim};

#[derive(Clone, Hash, Eq, PartialEq)]
enum Job {
    Object(String),
    Link(String),
    Call(String),
}

#[derive(Clone)]
enum Output {
    Object(Arc<host::Object>),
    Linked,
    Value(Arc<(Value, Vec<u8>)>),
}

pub struct Executor {
    services: HostServices,
    plan: BuildPlan,
    modules: HashMap<usize, TempModule>,
    root: PathBuf,
    max_time: std::time::Duration,
    show_output: bool,
    dependencies: Mutex<BTreeMap<usize, BTreeSet<usize>>>,
    orders: Vec<OnceLock<Vec<TargetIndex>>>,
    fingerprints: Vec<OnceLock<Result<String, String>>>,
    compiler_hash: OnceLock<Result<String, String>>,
    active: Mutex<std::collections::HashSet<(ThreadId, usize)>>,
    jobs: Active<Job, Result<Output, String>>,
}
impl Executor {
    pub fn new(
        plan: BuildPlan,
        modules: HashMap<usize, TempModule>,
        options: Options,
        services: HostServices,
    ) -> Self {
        Self {
            orders: plan.targets.iter().map(|_| OnceLock::new()).collect(),
            fingerprints: plan.targets.iter().map(|_| OnceLock::new()).collect(),
            plan,
            modules,
            services,
            root: options.cache_root.join(HOST),
            max_time: options.max_time,
            show_output: options.show_output,
            dependencies: Mutex::default(),
            compiler_hash: OnceLock::new(),
            active: Mutex::default(),
            jobs: Active::default(),
        }
    }

    // One wait graph for nested object compilation, linkage and execution.
    fn run_once(
        &self,
        key: Job,
        run: impl FnOnce() -> Result<Output, String>,
    ) -> Result<Output, String> {
        match self.jobs.claim(key) {
            Claim::Owner(owner) => {
                let value = run();
                owner.complete(value.clone());
                value
            }
            Claim::Ready(value) => value,
            Claim::Recursive(_) => Err("Cyclic CTFE module dependency".into()),
            Claim::Failed => Err("CTFE worker aborted".into()),
        }
    }
    fn worker(&self) -> Result<PathBuf, String> {
        worker::worker_path(&std::env::current_exe().map_err(|e| e.to_string())?)
    }
    pub fn take_dependencies(&self) -> BTreeMap<usize, BTreeSet<usize>> {
        std::mem::take(&mut *self.dependencies.lock().unwrap())
    }
    fn order(&self, owner: usize) -> &[TargetIndex] {
        self.orders[owner].get_or_init(|| self.plan.dependency_order(TargetIndex(owner)))
    }

    fn execute(&self, request: Invocation<'_>) -> Result<(Value, Vec<u8>), String> {
        let mut timing = mlc_builder::timing::Timer::new("ctfe");
        let key = self.key(request.owner, request.instance)?;
        timing.mark("fingerprint");
        let library = self
            .root
            .join("modules")
            .join(&key)
            .join(platform::HostOs::current()?.library());
        let entry = self.entry(&request, &key, &library)?;
        let args = entry.pack(request.values)?;
        let call = mlc_builder::artifacts::semantic_hash(&(
            &self.plan.targets[request.owner].module_name,
            request.name,
            request.instance,
            mlc_builder::artifacts::content_hash(&args),
        ))?;
        let Output::Value(result) = self.run_once(Job::Call(call.clone()), || {
            let cache = cache::ResultCache::new(&self.root, &call, &key, &library);
            let decode = |bytes: &[u8]| {
                let value = entry.result.decode(bytes)?;
                request.signature.validate_result(&value).ok()?;
                Some(value)
            };
            let result = if let Some((bytes, log)) = cache.load()
                && let Some(value) = decode(&bytes)
            {
                timing.mark("hit");
                (value, log)
            } else {
                timing.mark("miss");
                let execute = || {
                    worker::execute(
                        &self.worker()?,
                        &library,
                        &entry.symbol,
                        &args,
                        entry.result.size(),
                        self.max_time,
                        self.services.output,
                    )
                };
                let (bytes, log, value) = result::checked_execution(execute, decode)?;
                cache.publish(&bytes, &log)?;
                (value, log)
            };
            Ok(Output::Value(Arc::new(result)))
        })?
        else {
            unreachable!()
        };
        Ok((*result).clone())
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
        let (value, output) = self.execute(Invocation {
            owner,
            name: name.rsplit("::").next().unwrap(),
            instance: instance.as_ref(),
            signature,
            values: call.arguments,
        })?;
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
