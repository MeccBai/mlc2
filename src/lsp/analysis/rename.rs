use super::*;
use std::collections::{BTreeMap, BTreeSet};

// File ids are local to a plan. Canonical path and declaration offset survive
// indexing the same import through several project targets.
type Key = (PathBuf, usize);

impl Snapshot {
    fn rename_key(&self, file_id: usize, index: usize) -> Option<Key> {
        let file = &self.files[&file_id];
        let (TokenPack::Ident(name), span) = &file.lexed.tokens[index] else {
            return None;
        };
        if matches!(name.as_str(), "self" | "_" | "main") {
            return None;
        }
        let key = |id: usize, at: Span| {
            let target = self.files.get(&id)?;
            let token = target.lexed.tokens.get(
                target
                    .lexed
                    .tokens
                    .partition_point(|(_, s)| s.start < at.start),
            )?;
            (token.1.end <= at.end && matches!(&token.0,TokenPack::Ident(n) if n==name))
                .then(|| (target.path.clone(), token.1.start))
        };
        let parameter = || {
            file.params
                .iter()
                .find(|(scope, p)| {
                    scope.start <= span.start && span.end <= scope.end && p.name == *name
                })
                .and_then(|(_, p)| key(file_id, p.name_span))
        };
        if let Some(o) = self.occurrence(file_id, span.start, span.end) {
            if let Some((id, at)) = o.definition {
                if at.end == 0
                    && let Some(k) = parameter()
                {
                    return Some(k);
                }
                if let Some(k) = key(id.target_index(), at) {
                    return Some(k);
                }
            }
            if let Some(d) = o.symbol.as_ref().and_then(|s| self.declarations.get(s))
                && let Some(k) = key(d.file, d.span)
            {
                return Some(k);
            }
        }
        if self.declared_at(file_id, span.start).is_some() {
            return Some((file.path.clone(), span.start));
        }
        if file
            .lexed
            .tokens
            .get(index + 1)
            .is_some_and(|t| t.0.to_string() == "::")
            && self
                .module_paths
                .contains_key(&self.path_prefix(file_id, index))
        {
            return None;
        }
        if index > 0
            && matches!(
                file.lexed.tokens[index - 1].0.to_string().as_str(),
                "." | "->"
            )
        {
            return None;
        }
        if let Some(k) = parameter() {
            return Some(k);
        }
        let d = self.named(file_id, index)?;
        key(d.file, d.span)
    }
}

use super::super::{Saved, Watches, stamp};

#[derive(Default)]
pub(crate) struct Cache {
    extra: HashMap<(PathBuf, Option<String>), Snapshot>,
}

struct Workspace<'a> {
    saved: &'a HashMap<String, Saved>,
    watched: &'a Watches,
    sources: HashMap<PathBuf, &'a str>,
}

impl Cache {
    fn registration(index: usize) -> String {
        format!("rename:{index}")
    }

    pub(crate) fn invalidate(&mut self, watched: &Watches) {
        for i in 0..self.extra.len() {
            watched.remove(&Self::registration(i));
        }
        self.extra.clear();
    }

    fn snapshot<'a>(
        &'a mut self,
        path: &Path,
        workspace: &'a Workspace,
        library: Option<&str>,
    ) -> Result<&'a Snapshot, String> {
        if library.is_none() {
            for graph in workspace.saved.values().filter_map(|s| s.as_ref().ok()) {
                if graph.files[&graph.file].path == path
                    && (workspace.sources.is_empty()
                        || !graph
                            .files
                            .values()
                            .any(|f| workspace.sources.contains_key(&f.path)))
                {
                    return Ok(graph);
                }
            }
        }
        let index = self.extra.len();
        let entry = self
            .extra
            .entry((path.to_owned(), library.map(str::to_owned)));
        match entry {
            std::collections::hash_map::Entry::Occupied(e) => Ok(e.into_mut()),
            std::collections::hash_map::Entry::Vacant(e) => {
                let mut files = HashMap::new();
                let graph = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    analyze_target(
                        path,
                        |p| {
                            files.insert(p.to_owned(), stamp(p));
                        },
                        Some(&workspace.sources),
                        library,
                    )
                }))
                .map_err(|_| "Semantic analysis failed during rename")?
                .map_err(|_| format!("Cannot analyze {} for rename", path.display()))?;
                workspace.watched.insert(Self::registration(index), files);
                Ok(e.insert(graph))
            }
        }
    }

    pub(crate) fn request(
        &mut self,
        uri: &str,
        params: &Value,
        prepare: bool,
        buffers: &HashMap<String, Buffer>,
        saved: &HashMap<String, Saved>,
        watched: &Watches,
    ) -> Result<Value, String> {
        let Some(path) = positions::path(uri).and_then(|p| p.canonicalize().ok()) else {
            return Ok(Value::Null);
        };
        let root = path
            .parent()
            .unwrap()
            .ancestors()
            .find(|p| p.join("Project.toml").is_file() || p.join("project.toml").is_file())
            .unwrap_or(path.parent().unwrap());
        let opened: HashMap<_, _> = buffers
            .iter()
            .filter_map(|(uri, b)| {
                Some((
                    positions::path(uri)?.canonicalize().ok()?,
                    (uri, b.text.as_str()),
                ))
            })
            .collect();
        let sources = opened
            .iter()
            .filter(|(_, (uri, _))| buffers[*uri].dirty())
            .map(|(p, (_, text))| (p.clone(), *text))
            .collect();
        let workspace = Workspace {
            saved,
            watched,
            sources,
        };
        let initial = self.snapshot(&path, &workspace, None)?;
        let file = &initial.files[&initial.file];
        let Some(offset) = positions::offset(&file.text, &params["position"]) else {
            return Ok(Value::Null);
        };
        let Some((i, (_, span))) = file
            .lexed
            .tokens
            .iter()
            .enumerate()
            .find(|(_, (token, s))| {
                matches!(token, TokenPack::Ident(_)) && s.start <= offset && offset <= s.end
            })
        else {
            return Ok(Value::Null);
        };
        let Some(key) = initial.rename_key(initial.file, i) else {
            return Ok(Value::Null);
        };
        if !key.0.starts_with(root) || key.0.components().any(|c| c.as_os_str() == "packages") {
            return Ok(Value::Null);
        }
        let old = file.text[span.start..span.end].to_owned();
        if prepare {
            return Ok(
                json!({"range":positions::range(&file.text,span.start,span.end),"placeholder":old}),
            );
        }
        let new = params["newName"].as_str().ok_or("Missing newName")?;
        if matches!(new, "self" | "_")
            || !lexer::tokenize(new)
                .is_ok_and(|l| matches!(l.tokens.as_slice(),[(TokenPack::Ident(n),_)] if n==new))
        {
            return Err("Expected a single non-reserved identifier".into());
        }
        if new == old {
            return Ok(json!({"changes":{}}));
        }
        let mut changes: BTreeMap<String, BTreeMap<usize, Value>> = BTreeMap::new();
        let mut collect = |graph: &Snapshot| -> Result<(), String> {
            let Some((&owner, definition)) = graph.files.iter().find(|(_, f)| f.path == key.0)
            else {
                return Ok(());
            };
            let global = graph.declared_at(owner, key.1);
            if let Some(symbol) = global {
                if let Some((prefix, _)) = symbol.rsplit_once("::")
                    && graph.declarations.contains_key(&format!("{prefix}::{new}"))
                {
                    return Err(format!("Identifier {new} is already declared in {prefix}"));
                }
            } else if definition
                .params
                .iter()
                .any(|(s, p)| s.start <= key.1 && key.1 < s.end && p.name == new)
            {
                return Err(format!("Parameter {new} already exists"));
            }
            if global.is_none()
                && let Some(scope) = definition
                    .functions
                    .iter()
                    .find(|s| s.start <= key.1 && key.1 < s.end)
                && graph
                    .occurrences
                    .get(&owner)
                    .into_iter()
                    .flatten()
                    .any(|o| {
                        o.kind == "variable"
                            && o.definition == Some((FileId::from_target(owner), o.span))
                            && scope.start <= o.span.start
                            && o.span.end <= scope.end
                            && definition.text.get(o.span.start..o.span.end) == Some(new)
                    })
            {
                return Err(format!("Variable {new} already exists in this function"));
            }
            for (&id, f) in &graph.files {
                if !f.path.starts_with(root) || f.text.is_empty() {
                    continue;
                }
                if global.is_none() && id != owner {
                    continue;
                }
                let mut verified = false;
                for (index, (token, s)) in f.lexed.tokens.iter().enumerate() {
                    if !matches!(token,TokenPack::Ident(n) if n==&old)
                        || graph.rename_key(id, index).as_ref() != Some(&key)
                    {
                        continue;
                    }
                    // An external write may precede the next background tick.
                    if !verified && !opened.contains_key(&f.path) {
                        let current =
                            std::fs::read_to_string(&f.path).map_err(|e| e.to_string())?;
                        if lexer::without_utf8_bom(&current) != lexer::without_utf8_bom(&f.text) {
                            return Err(format!(
                                "{} changed on disk. Retry rename.",
                                f.path.display()
                            ));
                        }
                        verified = true;
                    }
                    let uri = opened
                        .get(&f.path)
                        .map_or_else(|| positions::uri(&f.path), |(u, _)| (*u).clone());
                    changes.entry(uri).or_default().insert(
                        s.start,
                        json!({"range":positions::range(&f.text,s.start,s.end),"newText":new}),
                    );
                }
            }
            Ok(())
        };
        let exported = initial
            .files
            .iter()
            .any(|(&id, f)| f.path == key.0 && initial.declared_at(id, key.1).is_some());
        collect(initial)?;
        if exported {
            let mut entries = BTreeSet::new();
            if let Some(project) = mlc_builder::project::ProjectFile::load(root)
                .map_err(|_| "Invalid project for rename")?
            {
                for t in &project.project.targets {
                    let file = t.source_path(root);
                    if file.is_dir() {
                        collect(self.snapshot(&file, &workspace, Some(&t.name))?)?;
                    } else {
                        entries.insert(file.canonicalize().map_err(|e| e.to_string())?);
                    }
                }
            }
            entries.extend(opened.keys().filter(|p| p.starts_with(root)).cloned());
            entries.remove(&path);
            for entry in entries {
                collect(self.snapshot(&entry, &workspace, None)?)?;
            }
        }
        let changes: BTreeMap<_, Vec<_>> = changes
            .into_iter()
            .map(|(k, v)| (k, v.into_values().collect()))
            .collect();
        Ok(json!({"changes":changes}))
    }
}
