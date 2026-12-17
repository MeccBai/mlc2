//! Host objects are built independently of target codegen. Only a new generic
//! specialization may require a synthetic function, never a new argument value.
use super::*;
use mlc_builder::artifacts::{self, content_hash};
use mlc_core::ast::linear::Callable;
use std::{collections::HashSet, rc::Rc};

#[derive(Serialize, Deserialize)]
pub(super) struct Object {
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
    fn object(&self, owner: usize, instance: Option<&str>) -> Result<Rc<Object>, String> {
        let key = self.key(owner, instance)?;
        if let Some(obj) = self.objects.borrow().get(&key) {
            return Ok(obj.clone());
        }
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
            let obj: Object = artifacts::cache::decode(&data).ok_or("Invalid CTFE object")?;
            if obj.host != HOST || obj.module != target.module_name {
                return Err(format!(
                    "CTFE object for {} does not match {HOST}",
                    target.module_name
                ));
            }
            obj
        } else {
            let path = self.object_path(&key);
            if let Some(obj) = artifacts::cache::read::<Object>(&path)? {
                obj
            } else {
                // Host analysis can re-enter the frontend deep inside target instantiation.
                let obj = stacker::grow(8 * 1024 * 1024, || self.compile(owner, instance))?;
                artifacts::cache::write(&path, &obj)?;
                obj
            }
        };
        let obj = Rc::new(obj);
        self.objects.borrow_mut().insert(key, obj.clone());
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
    pub(super) fn key(&self, owner: usize, instance: Option<&str>) -> Result<String, String> {
        artifacts::semantic_hash(&(self.fingerprint(owner)?, instance))
    }
    fn compile(&self, owner: usize, instance: Option<&str>) -> Result<Object, String> {
        let compiler = self.compiler()?;
        let mut package = PackageSymbolTable::new();
        package.ctfe_worker = true;
        let pipeline = mlc_builder::frontend::Pipeline {
            plan: &self.plan,
            layout: compiler.target_layout(),
        };
        let mut asts = vec![];
        for &id in self.order(owner) {
            let target = &self.plan.targets[id.0];
            let mut module = self.modules[&id.0].clone();
            if id.0 == owner
                && let Some(source) = instance
            {
                let tokens = mlc_syntax::lexer::tokenize(source).map_err(|e| e.message())?;
                let (wrapper, errors) = mlc_syntax::parser::parse(&tokens.tokens, source.len());
                if !errors.is_empty() {
                    return Err(format!("Cannot construct CTFE specialization: {errors:?}"));
                }
                module.extend(wrapper.ok_or("Missing CTFE specialization")?);
            }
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
            asts.push((id, ast));
        }
        for (id, ast) in &mut asts {
            if let TargetInput::Declaration(a) = &self.plan.targets[id.0].input {
                a.manifest
                    .symbols
                    .summary
                    .install(&mut package, FileId::from_target(id.0));
            }
            if matches!(self.plan.targets[id.0].input, TargetInput::Declaration(_))
                && !(id.0 == owner && instance.is_some())
            {
                if ast.has_globals() {
                    ast.analysis_globals(&mut package)
                }
            } else {
                pipeline.analyze(&mut package, ast);
            }
            if ast.config.is_poisoned() {
                (self.services.check)(ast)?
            }
        }
        let (_, ast) = asts.pop().expect("owner is last in dependency order");
        let mut functions = vec![];
        let mut entries = vec![];
        let mut dependencies = BTreeSet::new();
        let mut seen = HashSet::new();
        let mut pending = Vec::new();
        for f in ast.body {
            let node = Callable::of(&f);
            if node.is_instance(package.file(node.file()).unwrap()) {
                continue;
            }
            let wrapper = instance.is_some()
                && matches!(node,Callable::Function(i) if package.get_function(i,false).name.rsplit("::").next()==Some("__mlc_ctfe_value"));
            if instance.is_some() != wrapper {
                continue;
            }
            if !wrapper && !ast::ctfe_eligible(&package, node) {
                continue;
            }
            if let Callable::Function(id) = node {
                let sym = package.get_function(id, false);
                if wrapper || sym.constant {
                    entries.push((sym.name.rsplit("::").next().unwrap().to_owned(), id));
                }
            }
            seen.insert(node);
            pending.push(f);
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
            let id = Callable::of(&f).file().target_index();
            mlc_builder::eir::finalize_function(
                &mut f,
                &package,
                Default::default(),
                true,
                &self.plan.targets[id].file,
            )
            .map_err(|e| e.to_string())?;
            generator.generate(&package, f);
        }
        let mut ir = generator.finish().map_err(|e| format!("{e:?}"))?;
        ir.push_str(bridge::OUTPUT);
        let mut bridges = BTreeMap::new();
        for (name, id) in entries {
            let entry = bridge::Entry::emit(id, &package, &mut ir, platform::HostOs::current()?)?;
            bridges.insert(name, entry);
        }
        let file = tempfile::NamedTempFile::new()
            .map_err(|e| e.to_string())?
            .into_temp_path();
        compiler.emit_o3(ir, &file).map_err(|e| e.to_string())?;
        Ok(Object {
            host: HOST.into(),
            module: self.plan.targets[owner].module_name.clone(),
            entries: bridges,
            dependencies,
            code: cache::read(&file)?,
        })
    }

    pub(super) fn entry(
        &self,
        owner: usize,
        instance: Option<&str>,
        name: &str,
        key: &str,
        library: &Path,
    ) -> Result<bridge::Entry, String> {
        let module = self.object(owner, instance)?;
        let entry = module
            .entries
            .get(name)
            .ok_or_else(|| format!("No host CTFE implementation for {}::{name}", module.module))?
            .clone();
        if self.linked.borrow().contains(key) {
            return Ok(entry);
        }
        let dir = library.parent().unwrap();
        let platform = platform::HostOs::current()?;
        let digest = dir.join("library.hash");
        let object = dir.join(platform.object());
        if let Ok(bytes) = cache::read(library)
            && std::fs::read_to_string(&digest).ok().as_deref() == Some(&content_hash(&bytes))
            && cache::read(&object).is_ok_and(|v| v == module.code)
        {
            self.linked.borrow_mut().insert(key.into());
            return Ok(entry);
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
        self.linked.borrow_mut().insert(key.into());
        Ok(entry)
    }
}
