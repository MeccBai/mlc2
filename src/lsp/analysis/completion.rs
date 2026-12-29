use super::*;
use TempVisibility::{Api, Export, Public};
use mlc_semantic::ast::semantic::Receiver;
use mlc_semantic::ast::types::BaseType;
use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;

#[derive(Default)]
pub(super) struct Catalog {
    paths: HashMap<String, Vec<Item>>,
    members: HashMap<String, Vec<Item>>,
    aliases: UsingTable,
    pub(super) receivers: Vec<Receiver>,
    last: std::cell::RefCell<Option<(String, Vec<Item>)>>,
}

#[derive(Clone)]
struct Item {
    label: String,
    kind: u8,
    private: bool,
    mutable: bool,
}

impl Item {
    fn new(label: &str, kind: u8) -> Self {
        Self {
            label: label.into(),
            kind,
            private: false,
            mutable: false,
        }
    }
}

impl Catalog {
    pub(super) fn new(plan: &BuildPlan, modules: &HashMap<usize, TempModule>) -> Self {
        let mut catalog = Self {
            aliases: plan.visible_usings(plan.entry),
            ..Self::default()
        };
        let visible = plan.visible_imports(plan.entry);
        for id in &plan.order {
            let local = *id == plan.entry;
            if !local && !visible.contains(id) {
                continue;
            }
            let module = &plan.targets[id.0].module_name;
            let exported = |v| local || matches!(v, Export | Api);
            for (stmt, _) in &modules[&id.0] {
                let (name, kind) = match stmt {
                    TempGlobalStmt::Unit(u) if exported(u.visibility) => {
                        let fields = catalog
                            .members
                            .entry(format!("{module}::{}", u.name))
                            .or_default();
                        if !u.is_union {
                            fields.extend(u.members.iter().map(|m| Item {
                                label: m.name.clone(),
                                kind: 5,
                                private: !m.public,
                                mutable: false,
                            }));
                        }
                        (u.name.clone(), 22)
                    }
                    TempGlobalStmt::Enum(e) if exported(e.visibility) => {
                        catalog
                            .paths
                            .entry(format!("{module}::{}", e.name))
                            .or_default()
                            .extend(e.variants.iter().map(|(name, _)| Item::new(name, 20)));
                        (e.name.clone(), 13)
                    }
                    TempGlobalStmt::Func(f) if exported(f.symbol.visibility) => {
                        (f.symbol.name.clone(), 3)
                    }
                    TempGlobalStmt::Generic(g) if exported(g.visibility) => (g.name.clone(), 8),
                    TempGlobalStmt::Using(u) if exported(u.visibility) => (
                        format!("{}{}", u.name, if u.macro_target { "!" } else { "" }),
                        18,
                    ),
                    TempGlobalStmt::Interface(f) => {
                        let symbol = &f.symbol;
                        let Some((owner, _)) = &symbol.owner else {
                            continue;
                        };
                        if !exported(symbol.visibility) {
                            continue;
                        }
                        let owner = catalog.resolve(module, &owner.segments.join("::"));
                        let mut item = Item::new(&symbol.name, 2);
                        if symbol.receiver.present() {
                            item.mutable = symbol.receiver.mutable();
                            item.private = !matches!(symbol.visibility, Public | Api);
                            catalog.members.entry(owner).or_default().push(item);
                        } else {
                            catalog.paths.entry(owner).or_default().push(item);
                        }
                        continue;
                    }
                    _ => continue,
                };
                if !name.starts_with("__mlc_") {
                    catalog
                        .paths
                        .entry(module.clone())
                        .or_default()
                        .push(Item::new(&name, kind));
                }
            }
            // Expansion consumes macro declarations.
            if let TargetInput::Source { module: source, .. } = &plan.targets[id.0].input {
                for (item, _) in source {
                    if let TempGlobalStmt::MacroFunc(f) = item
                        && exported(f.visibility)
                        && f.receiver.is_none()
                    {
                        catalog
                            .paths
                            .entry(module.clone())
                            .or_default()
                            .push(Item::new(&format!("{}!", f.name), 3));
                    }
                }
            }
        }
        catalog
    }

    fn resolve(&self, module: &str, name: &str) -> String {
        static PRIMITIVES: LazyLock<HashSet<String>> = LazyLock::new(|| {
            BaseType::base_types()
                .into_iter()
                .map(|(_, ty)| ty.name())
                .chain([String::from("str")])
                .collect()
        });
        let key = if name.contains("::") || PRIMITIVES.contains(name) {
            name.to_owned()
        } else {
            format!("{module}::{name}")
        };
        self.aliases.get(&key).cloned().unwrap_or(key)
    }
}

struct Request {
    operator: String,
    owner: String,
    end: usize,
    start: usize,
    cursor: usize,
    tail: usize,
}

impl Request {
    fn parse(text: &str, position: &Value) -> Option<Self> {
        let cursor = positions::offset(text, position)?;
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let start = text[..cursor].trim_end_matches(word).len();
        let mut tail = text.len() - text[cursor..].trim_start_matches(word).len();
        if text[tail..].starts_with('!') && !text[tail..].starts_with("!=") {
            tail += 1;
        }
        let lexed = lexer::tokenize(&text[..start]).ok()?;
        let (op, rest) = lexed.tokens.split_last()?;
        if !text[op.1.end..start].trim().is_empty() {
            return None;
        }
        let operator = op.0.to_string();
        if !matches!(operator.as_str(), "::" | "." | "->") {
            return None;
        }
        let end = rest.last()?.1.end;
        let mut owner = String::new();
        if operator == "::" {
            let mut depth = 0;
            let mut parts = vec![];
            for (token, _) in rest.iter().rev() {
                let name = token.to_string();
                match name.as_str() {
                    ">" => depth += 1,
                    "<" if depth > 0 => depth -= 1,
                    _ if depth > 0 => (),
                    "::" => (),
                    _ if matches!(token, TokenPack::Ident(_)) || name == "self" => parts.push(name),
                    _ => break,
                }
            }
            parts.reverse();
            owner = parts.join("::");
            if owner.is_empty() {
                return None;
            }
        }
        Some(Self {
            operator,
            owner,
            end,
            start,
            cursor,
            tail,
        })
    }

    fn probe(&self, text: &str) -> String {
        let after = &text[self.tail..];
        let next = after.trim_start().chars().next();
        let semi = if matches!(next, Some(';' | ',' | ')' | ']' | '(' | '.')) {
            ""
        } else {
            ";"
        };
        format!("{}__mlc_completion{semi}{after}", &text[..self.start])
    }
}

impl Snapshot {
    fn candidates(&self, request: &Request) -> Option<Vec<Item>> {
        self.catalog_candidates(request, &self.completion)
    }
    fn catalog_candidates(&self, request: &Request, catalog: &Catalog) -> Option<Vec<Item>> {
        let file = &self.files[&self.file];
        let mut results = Vec::new();
        if request.operator == "::" {
            let name = &request.owner;
            let key = if let Some(id) = self.module_paths.get(name) {
                self.files[id].module.clone()
            } else {
                catalog.resolve(&file.module, name)
            };
            for path in self.module_paths.keys() {
                if let Some(rest) = path.strip_prefix(name).and_then(|s| s.strip_prefix("::")) {
                    results.push(Item::new(rest.split("::").next().unwrap(), 9));
                }
            }
            results.extend(catalog.paths.get(&key).into_iter().flatten().cloned());
        } else {
            let receiver = catalog
                .receivers
                .iter()
                .find(|o| o.span.end == request.end)?;
            let name = receiver.owner.split('<').next()?.trim();
            let owner = catalog.resolve(&file.module, name);
            for item in catalog.members.get(&owner).into_iter().flatten() {
                if (!item.private || receiver.on_self) && (!item.mutable || receiver.writable) {
                    results.push(item.clone());
                }
            }
        }
        Some(results)
    }
}

fn lookup(path: &Path, text: &str, request: &Request, saved: Option<&Snapshot>) -> Vec<Item> {
    if let Some(snapshot) = saved {
        let source = &snapshot.files[&snapshot.file].text;
        let same_prefix = source.get(..request.start) == Some(&text[..request.start]);
        if (request.operator == "::" || same_prefix)
            && let Some(items) = snapshot.candidates(request)
            && (same_prefix || !items.is_empty())
        {
            return items;
        }
    }
    // All prefixes at the same edit site normalize to the same probe.
    let probe = request.probe(text);
    if let Some(snapshot) = saved
        && let Some((key, items)) = &*snapshot.completion.last.borrow()
        && key == &probe
    {
        return items.clone();
    }
    let mut timing = mlc_builder::timing::Timer::new("lsp.probe");
    let items = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if let Some(snapshot) = saved
            && let Some(cache) = &snapshot.dependencies
            && let Some(catalog) = cache.probe(&probe)
        {
            timing.mark("reuse");
            return Ok(snapshot
                .catalog_candidates(request, &catalog)
                .unwrap_or_default());
        }
        let snapshot = analyze_source(
            path,
            |_| {},
            Some(&HashMap::from([(
                path.canonicalize().map_err(|e| e.to_string())?,
                probe.as_str(),
            )])),
        )?;
        timing.mark("analysis");
        let items = snapshot.candidates(request).unwrap_or_default();
        timing.mark("candidates");
        drop(snapshot);
        timing.mark("drop");
        Ok::<_, Report>(items)
    })) {
        Ok(Ok(items)) => items,
        Ok(Err(_)) => return Vec::new(),
        Err(_) => {
            eprintln!("mlc-lsp: semantic analysis failed during completion");
            return Vec::new();
        }
    };
    if let Some(snapshot) = saved {
        snapshot
            .completion
            .last
            .replace(Some((probe, items.clone())));
    }
    items
}

pub(in crate::lsp) fn complete(
    path: &Path,
    text: &str,
    position: &Value,
    saved: Option<&Snapshot>,
) -> Value {
    let Some(request) = Request::parse(text, position) else {
        return json!([]);
    };
    let range = positions::range(text, request.start, request.tail);
    let prefix = &text[request.start..request.cursor];
    let mut results = BTreeMap::new();
    for item in lookup(path, text, &request, saved) {
        let name = item.label;
        if name.starts_with(prefix) && !name.starts_with("__mlc_") {
            results.entry(name.clone()).or_insert_with(|| {
                json!({
                    "label":name,"kind":item.kind,"textEdit":{"range":range,"newText":name}
                })
            });
        }
    }
    Value::Array(results.into_values().collect())
}
