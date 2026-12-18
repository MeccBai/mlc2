//! Module objects contain ordinary helpers and non-generic entries. A specialized
//! object starts from the actual instance and links ordinary helpers by module.
use super::*;
use mlc_builder::artifacts::{self, content_hash};
use mlc_core::ast::linear::Callable;
use std::collections::HashSet;

#[derive(Serialize, Deserialize)]
pub(super) struct Object {
    #[serde(default)]
    key: String,
    host: String,
    module: String,
    pub entries: BTreeMap<String, bridge::Entry>,
    dependencies: BTreeSet<String>,
    code: Vec<u8>,
}

impl Executor {
    fn object_path(&self, key: &str) -> PathBuf {
        self.root.join("objects").join(key).with_extension("ctfe")
    }
    fn object(&self, owner: usize, instance: Option<&CtfeInstance>) -> Result<Arc<Object>, String> {
        let key = self.key(owner, instance)?;
        let Output::Object(obj) = self.run_once(Job::Object(key.clone()), || {
            let target = &self.plan.targets[owner];
            let obj = if let (None, TargetInput::Declaration(a)) = (instance, &target.input) {
                let path = a.path.with_extension("ctfe");
                let expected = a.manifest.config.ctfe_hash.as_ref().ok_or_else(|| {
                    format!(
                        "Missing host CTFE object for {} ({HOST})",
                        target.module_name
                    )
                })?;
                let data = cache::read(&path)?;
                if &content_hash(&data) != expected {
                    return Err(format!("Damaged CTFE object: {}", path.display()));
                }
                let obj: Object = artifacts::cache::decode(&data).ok_or_else(|| format!(
                    "Invalid or incompatible CTFE object for {}. Rebuild the package with this compiler.",
                    target.module_name
                ))?;
                if obj.host != HOST || obj.module != target.module_name {
                    return Err(format!(
                        "CTFE object for {} does not match {HOST}",
                        target.module_name
                    ));
                }
                obj
            } else {
                let path = self.object_path(&key);
                let valid = |obj: &Object| {
                    obj.key == key && obj.host == HOST && obj.module == target.module_name
                };
                if let Some(obj) = artifacts::cache::read::<Object>(&path)?.filter(valid) {
                    obj
                } else if instance.is_none()
                    && let Some(obj) = target.artifact_stems.iter().find_map(|stem| {
                        let host = stem.with_extension(mlc_manifest::CTFE_EXTENSION);
                        artifacts::cache::read::<Object>(&host)
                            .ok()
                            .flatten()
                            .filter(valid)
                    })
                {
                    // Source packages can reuse setup's host object even after a project
                    // clean. Keep a local copy for package_objects and offline rebuilds.
                    artifacts::cache::write(&path, &obj)?;
                    obj
                } else {
                    // A fresh pool worker may reach CTFE before any stack probe.
                    // On Windows stacker saves its thread-local limit from inside
                    // the new fiber, so initialize it on the original stack first.
                    #[cfg(windows)]
                    let _ = stacker::remaining_stack();
                    // Host analysis can re-enter the frontend deep inside target instantiation.
                    let obj = stacker::grow(8 * 1024 * 1024, || self.compile(owner, instance))?;
                    artifacts::cache::write(&path, &obj)?;
                    obj
                }
            };
            Ok(Output::Object(Arc::new(obj)))
        })?
        else {
            unreachable!()
        };
        Ok(obj)
    }

    pub fn package_objects(&self) -> Result<BTreeMap<usize, PathBuf>, String> {
        let mut result = BTreeMap::new();
        for id in &self.plan.order {
            let target = &self.plan.targets[id.0];
            if !matches!(target.input, TargetInput::Source { .. }) {
                continue;
            }
            if !self.modules[&id.0].iter().any(|(item, _)| match item {
                TempGlobalStmt::Func(f) => f.body.is_some() && f.symbol.generics.is_empty(),
                TempGlobalStmt::Interface(f) => f.body.is_some() && f.symbol.generics.is_empty(),
                _ => false,
            }) {
                continue;
            }
            self.object(id.0, None)?;
            result.insert(id.0, self.object_path(&self.key(id.0, None)?));
        }
        Ok(result)
    }
    pub(super) fn key(
        &self,
        owner: usize,
        instance: Option<&CtfeInstance>,
    ) -> Result<String, String> {
        artifacts::semantic_hash(&(self.fingerprint(owner)?, instance))
    }
    fn compile(&self, owner: usize, instance: Option<&CtfeInstance>) -> Result<Object, String> {
        // LLVM target machines belong to the worker that created them.
        thread_local! {
            static COMPILER: std::cell::OnceCell<Result<mlc_builder::llvm::IrCompiler,String>> = const { std::cell::OnceCell::new() };
        }
        COMPILER.with(|slot| {
            let compiler = slot
                .get_or_init(|| {
                    mlc_builder::llvm::IrCompiler::with_o3(HOST).map_err(|e| e.to_string())
                })
                .as_ref()
                .map_err(Clone::clone)?;
            let mut package = PackageSymbolTable::new();
            package.ctfe_worker = true;
            use mlc_builder::frontend::{Mode, Pipeline};
            let mut pipeline = Pipeline::new(&self.plan, compiler.target_layout(), Mode::Compile);
            let mut asts = vec![];
            for &id in self.order(owner) {
                let target = &self.plan.targets[id.0];
                let module = self.modules[&id.0].clone();
                let ast = pipeline.export(
                    &mut package,
                    id,
                    module,
                    target.file.to_string_lossy().into_owned(),
                    true,
                    |_| {},
                );
                if ast.config.is_poisoned() {
                    (self.services.check)(&ast)?
                }
                asts.push(ast);
            }
            for ast in &mut asts {
                pipeline
                    .analyze(&mut package, ast)
                    .map_err(|e| e.to_string())?;
                if ast.config.is_poisoned() {
                    (self.services.check)(ast)?
                }
            }
            let mut ast = asts.pop().expect("owner is last in dependency order");
            let root = if let Some(request) = instance {
                let result = request.instantiate(&mut ast.config, &mut package);
                if ast.config.is_poisoned() {
                    (self.services.check)(&ast)?;
                }
                Some((result?, request))
            } else {
                None
            };
            pipeline.finish(&mut package).map_err(|e| e.to_string())?;
            let mut functions = vec![];
            let mut entries = vec![];
            let mut dependencies = BTreeSet::new();
            let mut seen = HashSet::new();
            let mut pending = Vec::new();
            if let Some((id, request)) = root {
                let node = Callable::Function(id);
                if !ast::ctfe_eligible(&package, node) {
                    return Err(
                        "CTFE instance requires an unavailable or forbidden implementation".into(),
                    );
                }
                let body = node
                    .instance(package.file(node.file()).unwrap())
                    .expect("Pipeline collected the instantiated CTFE entry");
                entries.push((request.name.rsplit("::").next().unwrap().to_owned(), id));
                seen.insert(node);
                pending.push(body);
            } else {
                for f in ast.body {
                    let node = Callable::of(&f);
                    if node.is_instance(package.file(node.file()).unwrap())
                        || !ast::ctfe_eligible(&package, node)
                    {
                        continue;
                    }
                    if let Callable::Function(id) = node {
                        let sym = package.get_function(id, false);
                        if sym.constant {
                            entries.push((sym.name.rsplit("::").next().unwrap().to_owned(), id));
                        }
                    }
                    seen.insert(node);
                    pending.push(f);
                }
            }
            while let Some(f) = pending.pop() {
                let body = f.eir().map_err(|e| e.to_string())?;
                let releases = ast::types::unit_type::resource::releases(body, &package);
                for edge in body
                    .references()
                    .chain(releases.into_iter().map(Callable::Function))
                {
                    if !seen.insert(edge) {
                        continue;
                    }
                    if let Some(body) = edge.instance(package.file(edge.file()).unwrap()) {
                        if !ast::ctfe_eligible(&package, edge) {
                            return Err(
                                "CTFE instance requires an unavailable or forbidden implementation"
                                    .into(),
                            );
                        }
                        pending.push(body);
                    } else if edge.file().target_index() != owner || instance.is_some() {
                        let t = &self.plan.targets[edge.file().target_index()];
                        if !matches!(t.input, TargetInput::Builtin(_)) {
                            dependencies.insert(t.module_name.clone());
                        }
                    }
                }
                functions.push(f);
            }
            (self.services.qualify)(&mut package, &self.plan)?;
            let mut generator = IrGenerator::with_config(
                HOST.into(),
                mlc_codegen::CodegenConfig {
                    debug_info: false,
                    optimized: true,
                },
            );
            for mut f in functions {
                mlc_builder::eir::prepare_function(&mut f, &package, Default::default(), true);
                generator.generate(&package, f);
            }
            let mut ir = generator.finish().map_err(|e| format!("{e:?}"))?;
            ir.push_str(bridge::OUTPUT);
            let mut bridges = BTreeMap::new();
            for (name, id) in entries {
                let entry =
                    bridge::Entry::emit(id, &package, &mut ir, platform::HostOs::current()?)?;
                bridges.insert(name, entry);
            }
            let file = tempfile::NamedTempFile::new()
                .map_err(|e| e.to_string())?
                .into_temp_path();
            compiler.emit_o3(ir, &file).map_err(|e| e.to_string())?;
            Ok(Object {
                key: self.key(owner, instance)?,
                host: HOST.into(),
                module: self.plan.targets[owner].module_name.clone(),
                entries: bridges,
                dependencies,
                code: cache::read(&file)?,
            })
        })
    }

    pub(super) fn entry(
        &self,
        request: &Invocation<'_>,
        key: &str,
        library: &Path,
    ) -> Result<bridge::Entry, String> {
        let owner = request.owner;
        let name = request.name;
        let module = self.object(owner, request.instance)?;
        let entry = module
            .entries
            .get(name)
            .ok_or_else(|| format!("No host CTFE implementation for {}::{name}", module.module))?
            .clone();
        entry.validate(&request.signature)?;
        self.run_once(Job::Link(key.to_owned()), || {
            let dir = library.parent().unwrap();
            let platform = platform::HostOs::current()?;
            let digest = dir.join("library.hash");
            let object = dir.join(platform.object());
            if let Ok(bytes) = cache::read(library)
                && std::fs::read_to_string(&digest).ok().as_deref() == Some(&content_hash(&bytes))
                && cache::read(&object).is_ok_and(|v| v == module.code)
            {
                return Ok(Output::Linked);
            }
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            let staging = tempfile::tempdir_in(dir).map_err(|e| e.to_string())?;
            let mut dependencies = Vec::new();
            let mut pending = module.dependencies.clone();
            let mut seen = HashSet::new();
            while let Some(name) = pending.pop_first() {
                if !seen.insert(name.clone()) {
                    continue;
                }
                let id = self
                    .order(owner)
                    .iter()
                    .find(|i| self.plan.targets[i.0].module_name == name)
                    .ok_or_else(|| format!("CTFE dependency unavailable: {name}"))?;
                let dep = self.object(id.0, None)?;
                pending.extend(dep.dependencies.iter().cloned());
                let file = staging.path().join(format!("dep{}.o", dependencies.len()));
                std::fs::write(&file, &dep.code).map_err(|e| e.to_string())?;
                dependencies.push(file);
            }
            let file = staging.path().join(platform.library());
            cache::atomic(&object, &module.code)?;
            let worker = self.worker()?;
            platform.link(
                worker.parent().ok_or("Missing worker root")?,
                &object,
                &dependencies,
                &file,
                HOST,
                &self.services,
            )?;
            let bytes = cache::read(&file)?;
            cache::atomic(library, &bytes)?;
            cache::atomic(&digest, content_hash(&bytes).as_bytes())?;
            Ok(Output::Linked)
        })?;
        Ok(entry)
    }
}
