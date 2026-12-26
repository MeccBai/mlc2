//! Keep the immutable target plan alive across semantic workers. The first
//! host request publishes either a complete executor or the preparation error.
use super::{Executor, HOST, HostServices, Options};
use mlc_builder::{
    frontend::{Mode, Pipeline},
    plan::{BuildPlan, TargetInput},
};
use mlc_semantic::{
    ast::{
        config::Config,
        linear::{CompilerModel, ConstantData},
        symbols::SymbolLookup,
    },
    constant_eval::{CtfeCall, Executor as ConstantExecutor},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{Arc, OnceLock},
};

pub struct LazyExecutor {
    plan: Arc<BuildPlan>,
    triplet: String,
    options: Options,
    services: HostServices,
    executor: OnceLock<Result<Executor, String>>,
}

impl LazyExecutor {
    pub fn new(
        plan: Arc<BuildPlan>,
        triplet: String,
        options: Options,
        services: HostServices,
    ) -> Self {
        Self {
            plan,
            triplet,
            options,
            services,
            executor: OnceLock::new(),
        }
    }

    fn prepare(&self) -> Result<Executor, String> {
        let mut plan = Arc::clone(&self.plan);
        if self.triplet != HOST {
            Arc::make_mut(&mut plan)
                .select_host_sources()
                .map_err(|e| e.to_string())?;
        }
        // Use the frozen syntax, including Driver results. Target declarations
        // still have the target ABI even when evaluating them on the host.
        let mut modules = Pipeline::load(&plan, &self.triplet).map_err(|e| e.to_string())?;
        Pipeline::expand(&plan, &mut modules, Mode::Compile)?;
        Ok(Executor::from_plan(
            plan,
            modules,
            self.options.clone(),
            self.services,
        ))
    }

    fn host(&self) -> Result<&Executor, String> {
        self.executor
            .get_or_init(|| self.prepare())
            .as_ref()
            .map_err(Clone::clone)
    }

    pub fn take_dependencies(&self) -> BTreeMap<usize, BTreeSet<usize>> {
        match self.executor.get() {
            Some(Ok(host)) => host.take_dependencies(),
            _ => BTreeMap::new(),
        }
    }

    pub fn package_objects(&self) -> Result<BTreeMap<usize, PathBuf>, String> {
        // A library may need host sidecars even if no local CTFE call ran.
        // Only the expanded host syntax can identify all concrete helpers.
        if !self
            .plan
            .targets
            .iter()
            .any(|t| matches!(t.input, TargetInput::Source { .. }))
        {
            return Ok(BTreeMap::new());
        }
        self.host()?.package_objects()
    }
}

impl ConstantExecutor<CompilerModel> for LazyExecutor {
    fn ctfe_call(
        &self,
        call: CtfeCall<'_>,
        symbols: &dyn SymbolLookup,
        config: &mut Config,
    ) -> Result<Option<ConstantData>, String> {
        self.host()?.ctfe_call(call, symbols, config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mlc_builder::plan::ImportResolver;
    use std::path::Path;

    fn fixture(source: &str, triplet: &str) -> LazyExecutor {
        let dir = tempfile::tempdir().unwrap();
        let entry = dir.path().join("main.mml");
        std::fs::write(&entry, source).unwrap();
        let plan = BuildPlan::discover(&entry, &ImportResolver { lib_dirs: vec![] }).unwrap();
        LazyExecutor::new(
            Arc::new(plan),
            triplet.into(),
            Options {
                cache_root: dir.path().join("ctfe"),
                max_time: std::time::Duration::from_secs(1),
                show_output: false,
            },
            HostServices {
                output: |_| unreachable!(),
                check: |_| unreachable!(),
                qualify: |_, _| unreachable!(),
                library_roots: |_, _| unreachable!(),
                repository: Path::new("."),
            },
        )
    }

    #[test]
    fn dependency_collection_does_not_prepare_the_host() {
        let lazy = fixture("func main() {}", "thumbv7m-none-eabi");
        assert!(lazy.take_dependencies().is_empty());
        assert!(lazy.executor.get().is_none());
    }

    #[test]
    fn concurrent_requests_share_the_same_host_and_macro_results() {
        let lazy = fixture(
            "import std::meta; macro func answer!()->i32 { return 42; } func main()->i32 { return answer!(); }",
            HOST,
        );
        let mut expanded = Pipeline::load(&lazy.plan, HOST).unwrap();
        Pipeline::expand(&lazy.plan, &mut expanded, Mode::Compile).unwrap();
        std::thread::scope(|scope| {
            let barrier = Arc::new(std::sync::Barrier::new(4));
            for _ in 0..4 {
                let barrier = Arc::clone(&barrier);
                let lazy = &lazy;
                scope.spawn(move || {
                    barrier.wait();
                    let host = lazy.host().unwrap();
                    assert!(Arc::ptr_eq(&host.plan, &lazy.plan));
                    assert!(std::ptr::eq(host, lazy.host().unwrap()));
                });
            }
        });
        assert_eq!(lazy.host().unwrap().modules, expanded);
    }

    #[test]
    fn foreign_target_gets_a_private_host_plan() {
        let lazy = fixture("unit Record { pub n:i32; }", "thumbv7m-none-eabi");
        assert!(lazy.package_objects().unwrap().is_empty());
        let host = lazy.host().unwrap();
        assert!(!Arc::ptr_eq(&host.plan, &lazy.plan));
        assert_eq!(host.plan.triplet.as_deref(), Some(HOST));
        assert_eq!(lazy.plan.triplet, None);
    }
}
