use super::*;
use mlc_core::ast::builtins::BuiltinModule;
use std::collections::{BTreeSet, HashSet};

fn modified(path: &Path) -> Result<Option<SystemTime>, String> {
    match fs::metadata(path) {
        Ok(m) => m
            .modified()
            .map(Some)
            .map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

impl Dependencies {
    // Only local candidates can shadow a cached binding. Installed library search
    // is trusted until the search configuration changes or the selected file vanishes.
    pub(super) fn directories(
        &self,
        modules: &[Module],
    ) -> Result<BTreeMap<PathBuf, Directory>, String> {
        let mut dirs = BTreeMap::new();
        for (id, module) in modules.iter().enumerate() {
            let Some(file) = &module.file else { continue };
            for name in module.imports.keys() {
                let parts = name.split("::").map(str::to_owned).collect::<Vec<_>>();
                let roots = match BuiltinModule::for_import(&parts) {
                    Some(BuiltinModule::Meta | BuiltinModule::Ctfe) => continue,
                    Some(_) => {
                        BTreeSet::from([self.project_root.as_path(), self.entry.parent().unwrap()])
                    }
                    None if file.starts_with(&self.project_root)
                        || file.starts_with(self.entry.parent().unwrap()) =>
                    {
                        BTreeSet::from([file.parent().unwrap()])
                    }
                    None => continue,
                };
                for root in roots {
                    let path = root.join(parts[..parts.len() - 1].iter().collect::<PathBuf>());
                    let dir = match dirs.entry(path) {
                        std::collections::btree_map::Entry::Vacant(e) => {
                            let modified = modified(e.key())?;
                            e.insert(Directory {
                                modified,
                                edges: Vec::new(),
                            })
                        }
                        std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
                    };
                    dir.edges.push((id, name.clone()));
                }
            }
        }
        Ok(dirs)
    }

    pub(super) fn validate(&mut self, paths: &PathResolver) -> Result<bool, String> {
        let Some(snapshot) = &self.previous else {
            return Ok(false);
        };
        let mut timer = mlc_builder::timing::Timer::new("deps");
        let mut refreshed = false;
        let mut missing = HashSet::new();
        for (path, expected) in snapshot.files() {
            let stamp = Stamp::read(path)?;
            if stamp.as_ref() != snapshot.stamps.get(path) {
                if stamp.is_none() || expected.is_none() || hash(path)?.as_deref() != expected {
                    self.dirty.insert(path.to_owned());
                    if stamp.is_none() {
                        missing.insert(path);
                    }
                    continue;
                }
                refreshed = true;
            }
            if let Some(stamp) = stamp {
                self.verified.insert(path.to_owned(), stamp);
            }
        }

        timer.mark("files");
        let mut changed = HashSet::new();
        let mut updates = BTreeMap::new();
        for (path, dir) in &snapshot.directories {
            let now = modified(path)?;
            if now != dir.modified {
                changed.extend(dir.edges.iter().map(|(id, name)| (*id, name.as_str())));
                updates.insert(path, now);
            }
        }

        if self.dirty.is_empty() {
            for &(id, name) in &changed {
                let module = &snapshot.modules[id];
                let index = module.imports[name];
                let import =
                    ImportModule::new(name.split("::").map(str::to_owned).collect(), false);
                let file = module.file.as_ref().unwrap();
                let dest =
                    plan::resolve_import(paths, self.entry.parent().unwrap(), file, &import)?;
                if dest != snapshot.modules[index].file {
                    self.dirty.insert(file.clone());
                    break;
                }
            }
        }
        timer.mark("directories");
        if !self.dirty.is_empty() {
            self.resolved = snapshot.restore(&self.dirty, &missing, &changed)?;
            return Ok(false);
        }
        if refreshed || !updates.is_empty() {
            self.update(|index| {
                if let Some(current) = index.targets.get_mut(&self.target)
                    && current.config == snapshot.config
                    && current.link == snapshot.link
                    && current.stamps == snapshot.stamps
                    && current.directories == snapshot.directories
                {
                    current.stamps.clone_from(&self.verified);
                    for (path, time) in updates {
                        current.directories.get_mut(path).unwrap().modified = time;
                    }
                }
            })?;
        }
        Ok(true)
    }
}

impl Snapshot {
    fn restore(
        &self,
        dirty: &HashSet<PathBuf>,
        missing: &HashSet<&Path>,
        changed: &HashSet<(usize, &str)>,
    ) -> Result<plan::ResolvedImports, String> {
        let mut graph = plan::ResolvedImports::with_capacity(self.modules.len());
        for (id, module) in self.modules.iter().enumerate() {
            let Some(file) = &module.file else { continue };
            if missing.contains(file.as_path()) {
                continue;
            }
            let mut node = plan::CachedNode::default();
            let mut imports = Vec::with_capacity(module.imports.len());
            for (name, &index) in &module.imports {
                let dependency = self
                    .modules
                    .get(index)
                    .ok_or("Invalid import index in mlc.deps")?;
                let parts = name.split("::").map(str::to_owned).collect::<Vec<_>>();
                imports.push((
                    index,
                    ImportModule::new(parts.clone(), module.reexports.contains(&index)),
                ));
                // Leave changed edges unbound. The scanner resolves them only
                // if the edited entry still reaches the importer.
                if changed.contains(&(id, name.as_str()))
                    || dependency
                        .file
                        .as_deref()
                        .is_some_and(|p| missing.contains(p))
                {
                    continue;
                }
                node.bindings.insert(parts, dependency.file.clone());
            }
            if !dirty.contains(file) && module.requires.len() == imports.len() {
                let positions: std::collections::HashMap<_, _> = module
                    .requires
                    .iter()
                    .enumerate()
                    .map(|(pos, &index)| (index, pos))
                    .collect();
                imports.sort_by_key(|(index, _)| positions[index]);
                node.source = Some(plan::CachedSource {
                    digest: module.source.clone(),
                    imports: imports.into_iter().map(|(_, import)| import).collect(),
                });
            }
            graph.insert(file.clone(), node);
        }

        Ok(graph)
    }
}
