mod completion;
mod dependencies;
mod highlight;
pub(super) mod rename;
use super::{
    edits::{Buffer, View},
    positions,
};
pub(super) use completion::complete;
pub(super) use highlight::tokens;
use mlc_builder::{
    config::GlobalConfig,
    paths::PathResolver,
    plan::{BuildPlan, TargetInput},
};
use mlc_diagnostic::{Diagnostic, Report};
use mlc_semantic::{
    ast::{
        config::FileId,
        semantic::{Occurrence, SemanticIndex},
        symbols::{PackageSymbolTable, UsingTable},
    },
    parser::out::*,
};
use mlc_syntax::lexer::{self, Lexed, TokenPack};
use mlc_syntax::parser::documentation::{DocBlock, DocKey};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
};
#[derive(Clone)]
struct Declaration {
    builtin_doc: Option<Rc<str>>,
    file: usize,
    span: Span,
    kind: &'static str,
    ty: String,
}
struct File {
    path: PathBuf,
    text: String,
    lexed: Lexed,
    module: String,
    functions: Vec<Span>,
    params: Vec<(Span, TempParam)>,
    generics: Vec<(Span, TempGenericParam)>,
    reflected: Vec<(Span, Spanned<String>)>,
}
pub struct Snapshot {
    completion: completion::Catalog,
    dependencies: Option<dependencies::Cache>,
    pub(super) declares_main: bool,
    file: usize,
    files: HashMap<usize, File>,
    occurrences: HashMap<usize, Vec<Occurrence>>,
    declarations: HashMap<String, Declaration>,
    declaration_names: std::cell::OnceCell<HashMap<(usize, usize), String>>,
    documentation: HashMap<(usize, usize), Rc<str>>,
    module_paths: HashMap<String, usize>,
    import_paths: Vec<(Span, usize)>,
    diagnostics: Vec<Diagnostic>,
    usings: Vec<UsingTable>,
}
fn declaration(
    map: &mut HashMap<String, Declaration>,
    file: usize,
    module: &str,
    name: &str,
    span: Span,
    kind: &'static str,
) {
    map.insert(
        format!("{module}::{name}"),
        Declaration {
            builtin_doc: None,
            file,
            span,
            kind,
            ty: name.into(),
        },
    );
}
pub fn analyze(entry: &Path, watch: impl FnMut(&Path)) -> Result<Snapshot, Report> {
    analyze_source(entry, watch, None)
}

fn analyze_source(
    entry: &Path,
    watch: impl FnMut(&Path),
    editor: Option<&HashMap<PathBuf, &str>>,
) -> Result<Snapshot, Report> {
    analyze_target(entry, watch, editor, None)
}

fn analyze_target(
    entry: &Path,
    mut watch: impl FnMut(&Path),
    editor: Option<&HashMap<PathBuf, &str>>,
    library: Option<&str>,
) -> Result<Snapshot, Report> {
    let mut timing = mlc_builder::timing::Timer::new(if editor.is_some() {
        "lsp.overlay"
    } else {
        "lsp.saved"
    });
    let _recovery = mlc_diagnostic::ice::recoverable();
    let entry = entry.canonicalize().map_err(|e| e.to_string())?;
    let root = entry
        .ancestors()
        .find(|p| p.join("Project.toml").is_file() || p.join("project.toml").is_file())
        .unwrap_or(entry.parent().unwrap());
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let project = mlc_builder::project::ProjectFile::load(root)?;
    let target = project.as_ref().and_then(|p| {
        p.project.targets.iter().find(|target| {
            if let Some(name) = library {
                return target.name == name;
            }
            let Ok(source) = target.source_path(root).canonicalize() else {
                return false;
            };
            if source.is_file() {
                return source == entry;
            }
            target.kind != mlc_builder::project::TargetKind::Bin
                && entry.strip_prefix(source).is_ok_and(|relative| {
                    relative
                        .with_extension("")
                        .iter()
                        .next()
                        .is_some_and(|part| part == target.name.as_str())
                })
        })
    });
    let global = GlobalConfig::load_default()?;
    let mut paths = PathResolver::new(&exe, root, target.map(|t| t.name.as_str()), &global)?;
    if let Some(target) = target
        && target.kind != mlc_builder::project::TargetKind::Bin
    {
        let source = target.source_path(root);
        if source.is_dir() {
            paths.package_identity = Some((source, target.name.clone()));
        }
    }
    paths.resolve_index_packages()?;
    // Resolve non-entry modules in their consumer's context, including ordinary
    // targets. A successful isolated lookup need not select the same package.
    if target.is_none()
        && let Some(project) = &project
    {
        for candidate in &project.project.targets {
            let Ok(mut owner) = PathResolver::new(&exe, root, Some(&candidate.name), &global)
            else {
                continue;
            };
            let source = candidate.source_path(root);
            if source.is_dir() {
                owner.package_identity = Some((source.clone(), candidate.name.clone()));
            }
            if owner.resolve_index_packages().is_err() {
                continue;
            }
            if let Ok(graph) = dependencies::discover(&source, &owner, None)
                && graph.targets.iter().any(|module| module.file == entry)
            {
                paths = owner;
                break;
            }
        }
    }
    timing.mark("resolve");
    let mut plan = dependencies::discover(&entry, &paths, editor)?;
    timing.mark("discovery");
    for target in &plan.targets {
        if !matches!(target.input, TargetInput::Builtin(_)) {
            watch(&target.file);
        }
    }
    watch(&root.join("Project.toml"));
    watch(&root.join("project.toml"));
    mlc_builder::driver::index::restore(&mut plan, &paths, watch)?;
    timing.mark("driver");
    let layout = mlc_builder::llvm::IrCompiler::init(&paths.triplet)
        .map_err(|e| e.to_string())?
        .target_layout();
    timing.mark("layout");
    let mut files = HashMap::new();
    use mlc_builder::frontend::{Mode, Pipeline};
    let mut parsed_modules = Pipeline::load(&plan, &paths.triplet)?;
    timing.mark("load");
    let mut declarations = HashMap::new();
    let mut documentation = HashMap::new();
    let mut declares_main = false;
    for id in &plan.order {
        let target = &plan.targets[id.0];
        let module = &parsed_modules[&id.0];
        let (text, path) = match &target.input {
            TargetInput::Builtin(_) => (String::new(), target.file.clone()),
            TargetInput::Source { text, .. } => (text.clone(), target.file.clone()),
            TargetInput::Declaration(artifact) => {
                let manifest = &artifact.manifest;
                let path = if manifest.config.source_file.is_empty() {
                    target.file.clone()
                } else {
                    PathBuf::from(&manifest.config.source_file)
                };
                (
                    artifact
                        .source_text
                        .as_deref()
                        .map(str::to_owned)
                        .unwrap_or_else(|| std::fs::read_to_string(&path).unwrap_or_default()),
                    path,
                )
            }
        };
        let mut functions = vec![];
        let mut params = vec![];
        let mut generics = vec![];
        let mut reflected = Vec::new();
        let mut receivers = vec![];
        for (item, span) in module {
            if let TargetInput::Source { docs, .. } = &target.input
                && let Some(doc) = docs.id(*span)
                && let Some(name) = documented_name(item)
            {
                let markdown: Rc<str> = render_documentation(docs.get(doc), &text).into();
                documentation.insert((id.0, span.start), Rc::clone(&markdown));
                documentation.insert((id.0, name.start), markdown);
            }
            match item {
                TempGlobalStmt::Unit(unit) => {
                    generics.extend(unit.generics.iter().cloned().map(|g| (*span, g)));
                    declaration(
                        &mut declarations,
                        id.0,
                        &target.module_name,
                        &unit.name,
                        unit.name_span,
                        if unit.is_union { "type" } else { "class" },
                    );
                    for member in &unit.members {
                        declaration(
                            &mut declarations,
                            id.0,
                            &target.module_name,
                            &format!("{}::{}", unit.name, member.name),
                            member.name_span,
                            "property",
                        );
                    }
                }
                TempGlobalStmt::Enum(e) => {
                    declaration(
                        &mut declarations,
                        id.0,
                        &target.module_name,
                        &e.name,
                        e.name_span,
                        "enum",
                    );
                    if let TargetInput::Builtin(module) = &target.input
                        && let Some(d) =
                            declarations.get_mut(&format!("{}::{}", target.module_name, e.name))
                    {
                        d.builtin_doc = module.documentation(&e.name).map(Rc::from);
                    }
                    for (name, span) in &e.variants {
                        declaration(
                            &mut declarations,
                            id.0,
                            &target.module_name,
                            &format!("{}::{name}", e.name),
                            *span,
                            "enumMember",
                        );
                    }
                }
                TempGlobalStmt::Func(f) => {
                    functions.push(*span);
                    declares_main |= *id == plan.entry && f.symbol.name == "main";
                    generics.extend(f.symbol.generics.iter().cloned().map(|g| (*span, g)));
                    declaration(
                        &mut declarations,
                        id.0,
                        &target.module_name,
                        &f.symbol.name,
                        f.symbol.name_span,
                        "function",
                    );
                    if let Some(d) =
                        declarations.get_mut(&format!("{}::{}", target.module_name, f.symbol.name))
                    {
                        d.ty = source_signature(&f.symbol, &text);
                        if let TargetInput::Builtin(module) = &target.input {
                            // Synthetic declarations share a zero span, so key docs by symbol.
                            d.builtin_doc = module.documentation(&f.symbol.name).map(Rc::from);
                        }
                    }
                    params.extend(f.symbol.params.iter().cloned().map(|p| (*span, p)));
                }
                TempGlobalStmt::Interface(f) => {
                    functions.push(*span);
                    if f.symbol.receiver.present() {
                        receivers.push((*span, f.symbol.name_span));
                    }
                    generics.extend(f.symbol.generics.iter().cloned().map(|g| (*span, g)));
                    let name = f
                        .symbol
                        .owner
                        .as_ref()
                        .map(|(p, _)| format!("{}::{}", p.segments.join("::"), f.symbol.name))
                        .unwrap_or_else(|| f.symbol.name.clone());
                    declaration(
                        &mut declarations,
                        id.0,
                        &target.module_name,
                        &name,
                        f.symbol.name_span,
                        "method",
                    );
                    params.extend(f.symbol.params.iter().cloned().map(|p| (*span, p)));
                }
                TempGlobalStmt::Generic(g) => {
                    declaration(
                        &mut declarations,
                        id.0,
                        &target.module_name,
                        &g.name,
                        g.name_span,
                        "type",
                    );
                    generics.extend(g.parameters.iter().cloned().map(|p| (*span, p)));
                    g.visit_interfaces(|scope, local, items| {
                        generics.extend(local.iter().cloned().map(|p| (scope, p)));
                        for (requirement, method_scope) in items {
                            if let TempConstraints::Interface(method) = requirement {
                                if method.receiver.present() {
                                    receivers.push((*method_scope, method.name_span));
                                }
                                generics.extend(
                                    method.generics.iter().cloned().map(|p| (*method_scope, p)),
                                );
                                params.extend(
                                    method.params.iter().cloned().map(|p| (*method_scope, p)),
                                );
                            }
                        }
                    });
                }
                TempGlobalStmt::MacroFunc(f) => {
                    mlc_macros::reflection_bindings(&f.body, &mut reflected);
                    if let Some(receiver) = &f.receiver {
                        receivers.push((*span, f.name_span));
                        generics.push((
                            *span,
                            TempGenericParam {
                                receiver_slot: None,
                                specialization: None,
                                const_type: None,
                                name: receiver.type_parameter.clone(),
                                name_span: f.name_span,
                                constraint: None,
                                argument_owner: None,
                                constraint_args: vec![],
                            },
                        ));
                    }
                    declaration(
                        &mut declarations,
                        id.0,
                        &target.module_name,
                        &format!("{}!", f.name),
                        f.name_span,
                        "macro",
                    );
                    params.extend(f.params.iter().cloned().map(|p| (*span, p)));
                }
                TempGlobalStmt::MacroBinding(b) => {
                    declaration(
                        &mut declarations,
                        id.0,
                        &target.module_name,
                        &b.symbol.name,
                        b.symbol.name_span,
                        "method",
                    );
                    if b.symbol.receiver.present() {
                        receivers.push((*span, b.symbol.name_span));
                    }
                    params.extend(b.symbol.params.iter().cloned().map(|p| (*span, p)));
                }
                TempGlobalStmt::Using(u) => {
                    declaration(
                        &mut declarations,
                        id.0,
                        &target.module_name,
                        &u.name,
                        u.name_span,
                        "type",
                    );
                }
                _ => {}
            }
        }
        let lexed = if text.is_empty() {
            lexer::tokenize("").unwrap()
        } else {
            lexer::tokenize(&text).map_err(|e| e.message())?
        };
        // Receivers live in the receiver kind rather than symbol.params.
        // Keep their real declaration token, including for uninstantiated methods.
        for (scope, name) in receivers {
            if let Some((_, span)) = lexed
                .tokens
                .iter()
                .skip_while(|(_, s)| s.start < name.end)
                .take_while(|(_, s)| s.end <= scope.end)
                .find(|(token, _)| matches!(token,TokenPack::Ident(name) if name=="self"))
            {
                params.push((
                    scope,
                    TempParam {
                        attributes: Vec::new(),
                        environment: false,
                        binding: mlc_syntax::parser::out::ParamBinding::Val,
                        name: "self".into(),
                        name_span: *span,
                        ty: None,
                    },
                ));
            }
        }
        files.insert(
            id.0,
            File {
                path,
                text,
                lexed,
                module: target.module_name.clone(),
                functions,
                params,
                generics,
                reflected,
            },
        );
    }
    timing.mark("declarations");
    let expanded = Pipeline::expand(&plan, &mut parsed_modules, Mode::Index)?;
    timing.mark("expand");
    let mut completion = completion::Catalog::new(&plan, &parsed_modules);
    let macro_calls = expanded.calls;
    let mut diagnostics: Vec<_> = expanded
        .issues
        .into_iter()
        .map(|issue| {
            let file = &files[&issue.owner];
            Diagnostic::error(issue.message).at(
                file.path.to_string_lossy(),
                std::sync::Arc::<str>::from(file.text.as_str()),
                issue.span.start..issue.span.end,
            )
        })
        .collect();
    timing.mark("catalog");
    let cacheable = editor.is_none()
        && entry.is_file()
        && !paths.driver
        && matches!(
            &plan.targets[plan.entry.0].input,
            TargetInput::Source { generated: 0, .. }
        );
    let mut package = PackageSymbolTable::new();
    let mut indexes = HashMap::new();
    let mut pipeline = Pipeline::new(&plan, layout, Mode::Index);
    let mut can_finish = true;
    let mut published = None;
    let mut changed_modules = HashMap::new();
    let layers = dependencies::layers(&plan);
    for layer in layers {
        if cacheable && layer.as_slice() == [plan.entry] && can_finish {
            published = Some(package.worker_view());
        }
        let mut asts = Vec::with_capacity(layer.len());
        for id in layer {
            let file = &files[&id.0];
            let index = SemanticIndex::default();
            let module = parsed_modules.remove(&id.0).unwrap();
            if cacheable
                && id != plan.entry
                && !matches!(&plan.targets[id.0].input,
                TargetInput::Source {module:raw,..} if raw==&module)
            {
                changed_modules.insert(id.0, module.clone());
            }
            let ast = pipeline.export(
                &mut package,
                id,
                module,
                file.path.to_string_lossy().into_owned(),
                paths.mode.optimized(),
                |config| {
                    config.set_source_lines(file.lexed.lines.clone());
                    config.set_semantic_index(Some(index.clone()));
                },
            );
            indexes.insert(id.0, index);
            asts.push((id.0, ast));
        }
        timing.mark("export");
        let mut ready: Vec<_> = asts
            .iter_mut()
            .filter_map(|(_, ast)| (!ast.config.is_poisoned()).then_some(ast))
            .collect();
        // Do not run CTFE, the optimizer or IR generation during indexing.
        if !ready.is_empty() {
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                pipeline.analyze_modules(&mut package, &mut ready)
            })) {
                Ok(Ok(())) => {}
                Ok(Err(report)) => diagnostics.extend(report.diagnostics),
                Err(panic) => {
                    can_finish = false;
                    let message = panic
                        .downcast_ref::<String>()
                        .cloned()
                        .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
                        .unwrap_or_else(|| "Semantic analysis failed".into());
                    diagnostics.push(Diagnostic::error(message).at(
                        entry.to_string_lossy(),
                        std::sync::Arc::<str>::from(files[&plan.entry.0].text.as_str()),
                        0..0,
                    ));
                }
            }
        }
        for (id, ast) in &asts {
            can_finish &= !ast.config.is_poisoned();
            let source: std::sync::Arc<str> = files[id].text.as_str().into();
            diagnostics.extend(ast.config.error_handle().diagnostics(source.clone()));
            diagnostics.extend(ast.config.warning_handle().warnings.iter().map(|w| {
                let message = w.warning.to_string();
                let diagnostic = if plan.strict_for(*id) {
                    Diagnostic::error(message)
                } else {
                    Diagnostic::warning(message)
                };
                diagnostic.at(
                    files[id].path.to_string_lossy(),
                    source.clone(),
                    w.span.start..w.span.end,
                )
            }));
        }
        timing.mark("analyze");
    }
    if can_finish && let Err(report) = pipeline.finish(&mut package) {
        diagnostics.extend(report.diagnostics);
    }
    timing.mark("finish");
    completion.receivers = indexes[&plan.entry.0].receivers();
    let mut occurrences: HashMap<usize, Vec<Occurrence>> = indexes
        .into_iter()
        .map(|(id, index)| (id, index.snapshot()))
        .collect();
    for call in macro_calls {
        occurrences.entry(call.owner).or_default().insert(
            0,
            Occurrence {
                symbol: None,
                span: call.span,
                ty: call.signature,
                kind: "macro",
                definition: Some((FileId::from_target(call.definition.0), call.definition.1)),
                parameters: call.parameters,
            },
        );
    }
    for (&id, file) in &files {
        for (index, (token, span)) in file.lexed.tokens.iter().enumerate() {
            let binding = |name: &str| {
                file.reflected.iter().rev().find(|(scope, binding)| {
                    binding.0 == name && binding.1.start <= span.start && span.end <= scope.end
                })
            };
            let name = token.to_string();
            let info = if index >= 2
                && file.lexed.tokens[index - 1].0.to_string() == "."
                && binding(&file.lexed.tokens[index - 2].0.to_string()).is_some()
            {
                match name.as_str() {
                    "type" => Some(("std::meta::Type", "property", None)),
                    "name" => Some(("std::meta::Name", "property", None)),
                    _ => None,
                }
            } else {
                binding(&name).map(|(_, binding)| {
                    (
                        "std::meta::Arg",
                        "variable",
                        Some((FileId::from_target(id), binding.1)),
                    )
                })
            };
            if let Some((ty, kind, definition)) = info {
                occurrences.entry(id).or_default().push(Occurrence {
                    symbol: None,
                    span: *span,
                    ty: ty.into(),
                    kind,
                    definition,
                    parameters: vec![],
                });
            }
        }
    }
    timing.mark("occurrences");
    let entry = &plan.targets[plan.entry.0];
    let mut module_paths: HashMap<_, _> = plan
        .visible_imports(plan.entry)
        .into_iter()
        .map(|id| (plan.targets[id.0].module_name.clone(), id.0))
        .collect();
    module_paths.extend(
        entry
            .imports
            .iter()
            .map(|(path, id)| (path.join("::"), id.0)),
    );
    let import_paths = match &entry.input {
        TargetInput::Source { module, .. } => module
            .iter()
            .filter_map(|(item, span)| {
                let TempGlobalStmt::Import(import) = item else {
                    return None;
                };
                Some((*span, entry.imports.get(import.path())?.0))
            })
            .collect(),
        _ => Vec::new(),
    };
    timing.mark("imports");
    let usings = plan
        .targets
        .iter()
        .map(|target| target.usings.clone())
        .collect();
    Ok(Snapshot {
        completion,
        declares_main,
        file: plan.entry.0,
        files,
        occurrences,
        declarations,
        declaration_names: Default::default(),
        documentation,
        module_paths,
        import_paths,
        diagnostics,
        usings,
        dependencies: published.map(|package| dependencies::Cache {
            plan,
            package,
            layout,
            triplet: paths.triplet.clone(),
            release: paths.mode.optimized(),
            changed_modules,
        }),
    })
}
impl Snapshot {
    fn declared_at(&self, id: usize, start: usize) -> Option<&str> {
        self.declaration_names
            .get_or_init(|| {
                self.declarations
                    .iter()
                    .map(|(name, d)| ((d.file, d.span.start), name.clone()))
                    .collect()
            })
            .get(&(id, start))
            .map(String::as_str)
    }
    fn occurrence(&self, id: usize, start: usize, end: usize) -> Option<&Occurrence> {
        self.occurrences
            .get(&id)?
            .iter()
            .filter(|o| o.span.start <= start && o.span.end >= end)
            .min_by_key(|o| {
                (
                    o.span.end - o.span.start,
                    usize::from(o.definition.is_none()),
                )
            })
    }
    fn path_prefix(&self, id: usize, index: usize) -> String {
        let file = &self.files[&id];
        let tokens = &file.lexed.tokens;
        let mut start = index;
        while start >= 2
            && tokens[start - 1].0.to_string() == "::"
            && matches!(tokens[start - 2].0, TokenPack::Ident(_))
        {
            start -= 2;
        }
        tokens[start..=index]
            .iter()
            .map(|t| t.0.to_string())
            .collect()
    }

    fn named(&self, id: usize, index: usize) -> Option<&Declaration> {
        let file = &self.files[&id];
        let tokens = &file.lexed.tokens;
        let mut name = self.path_prefix(id, index);
        if tokens
            .get(index + 1)
            .is_some_and(|t| t.0.to_string() == "!")
        {
            name.push('!');
        }
        self.declarations
            .get(&format!("{}::{name}", file.module))
            .or_else(|| self.declarations.get(&name))
    }
    fn module_definition(&self, index: usize) -> Option<&File> {
        let tokens = &self.files[&self.file].lexed.tokens;
        let token = &tokens[index];
        let separator = TokenPack::Operator(lexer::token::Token::ColonColon);
        if tokens
            .get(index + 1)
            .is_some_and(|next| next.0 == separator)
        {
            let mut path = self.path_prefix(self.file, index);
            let mut end = index;
            loop {
                if let Some(target) = self
                    .module_paths
                    .get(&path)
                    .and_then(|id| self.files.get(id))
                    && target.path.is_file()
                {
                    return Some(target);
                }
                match tokens.get(end + 1..end + 3) {
                    Some([(operator, _), (TokenPack::Ident(segment), _)])
                        if *operator == separator =>
                    {
                        path.push_str("::");
                        path.push_str(segment);
                        end += 2;
                    }
                    _ => break,
                }
            }
        }
        self.import_paths
            .iter()
            .find(|(span, _)| span.start <= token.1.start && token.1.end <= span.end)
            .and_then(|(_, id)| self.files.get(id))
            .filter(|target| target.path.is_file())
    }

    fn definition(&self, index: usize, o: Option<&Occurrence>) -> Option<Value> {
        let file = &self.files[&self.file];
        let token = &file.lexed.tokens[index];
        if let TokenPack::Ident(_) = token.0
            && let Some(target) = self.module_definition(index)
        {
            return Some(
                json!({"uri":positions::uri(&target.path),"range":positions::range(&target.text,0,0)}),
            );
        }
        if let Some(d) = self.named(self.file, index).or_else(|| {
            o.and_then(|o| o.symbol.as_ref())
                .and_then(|name| self.declarations.get(name))
        }) {
            let target = self.files.get(&d.file)?;
            if target.text.is_empty() {
                return None;
            }
            return Some(
                json!({"uri":positions::uri(&target.path),"range":positions::range(&target.text,d.span.start,d.span.end)}),
            );
        }
        let (id, mut span) = o?.definition?;
        let target = self.files.get(&id.target_index())?;
        if span.end == 0 {
            let name = token.0.to_string();
            span = target
                .params
                .iter()
                .find(|(scope, p)| {
                    scope.start <= token.1.start && scope.end >= token.1.end && p.name == name
                })?
                .1
                .name_span;
        }
        if target.text.is_empty() || span.end > target.text.len() {
            return None;
        }
        Some(
            json!({"uri":positions::uri(&target.path),"range":positions::range(&target.text,span.start,span.end)}),
        )
    }
    pub fn query(&self, method: &str, params: &Value, buffer: Option<&Buffer>) -> Value {
        let file = &self.files[&self.file];
        let view = View::new(&file.text, buffer);
        if method == "textDocument/diagnostic" {
            return diagnostic_report(
                &Report::new(self.diagnostics.clone()),
                &file.path,
                &file.text,
            );
        }
        if method == "textDocument/inlayHint" {
            let mut hints = vec![];
            let range_start = positions::offset(view.text, &params["range"]["start"]).unwrap_or(0);
            let range_end =
                positions::offset(view.text, &params["range"]["end"]).unwrap_or(view.text.len());
            for o in self.occurrences.get(&self.file).into_iter().flatten() {
                if o.symbol
                    .as_deref()
                    .is_some_and(mlc_syntax::language::is_macro_internal)
                {
                    continue;
                }
                for (span, name) in &o.parameters {
                    let Some(live) = view.project(span.start..span.end) else {
                        continue;
                    };
                    if live.start < range_start || live.start > range_end {
                        continue;
                    }
                    let position = positions::position(view.text, live.start);
                    let hint = json!({"position":position,"label":format!("{name}:"),"kind":2,"paddingRight":true});
                    if !hints.contains(&hint) {
                        hints.push(hint);
                    }
                }
            }
            for o in self.occurrences.get(&self.file).into_iter().flatten() {
                let Some(live) = view.project(o.span.start..o.span.end) else {
                    continue;
                };
                if live.end < range_start
                    || live.end > range_end
                    || o.kind != "variable"
                    || o.span.end > file.text.len()
                    || o.definition != Some((FileId::from_target(self.file), o.span))
                    || file.text[o.span.end..].trim_start().starts_with(':')
                {
                    continue;
                }
                let hint = json!({"position":positions::position(view.text,live.end),"label":format!(": {}",compact_generics(&o.ty)),"kind":1,"paddingLeft":false});
                if !hints.contains(&hint) {
                    hints.push(hint);
                }
            }
            hints.sort_by_key(|h| {
                (
                    h["position"]["line"].as_u64(),
                    h["position"]["character"].as_u64(),
                )
            });
            return json!(hints);
        }
        let Some(offset) = view.cursor(&params["position"]) else {
            return Value::Null;
        };
        let Some((index, token)) = file
            .lexed
            .tokens
            .iter()
            .enumerate()
            .find(|(_, t)| t.1.start <= offset && offset < t.1.end)
        else {
            return Value::Null;
        };
        let Some(live) = view.project(token.1.start..token.1.end) else {
            return Value::Null;
        };
        let occurrence = self.occurrence(self.file, token.1.start, token.1.end);
        if method == "textDocument/definition" {
            return self.definition(index, occurrence).unwrap_or(Value::Null);
        }
        let ty = self
            .reflection_signature(index)
            .map(str::to_owned)
            .or_else(|| {
                occurrence
                    .map(|o| {
                        if matches!(o.kind, "variable" | "parameter") {
                            if let Some((file, span)) = o.definition {
                                if let Some(declaration) = self
                                    .occurrences
                                    .get(&file.target_index())
                                    .and_then(|items| {
                                        items.iter().find(|d| {
                                            d.span == span
                                                && d.kind == "variable"
                                                && d.definition == Some((file, span))
                                        })
                                    })
                                {
                                    return declaration.ty.clone();
                                }
                            }
                        }
                        o.ty.clone()
                    })
                    .or_else(|| {
                        file.params
                            .iter()
                            .find(|(_, p)| {
                                p.name_span.start <= token.1.start && p.name_span.end >= token.1.end
                            })
                            .and_then(|(_, p)| p.ty.as_ref())
                            .map(|(_, span)| {
                                mlc_semantic::ast::semantic::short_name(
                                    &file.text[span.start..span.end],
                                )
                            })
                    })
                    .or_else(|| self.named(self.file, index).map(|d| d.ty.clone()))
            });
        let Some(ty) = ty else {
            return Value::Null;
        };
        let doc = if let Some((id, span)) = occurrence.and_then(|o| o.definition) {
            self.documentation.get(&(id.target_index(), span.start))
        } else if let Some(symbol) = occurrence.and_then(|o| o.symbol.as_ref()) {
            self.declarations
                .get(symbol)
                .and_then(|d| self.documentation.get(&(d.file, d.span.start)))
        } else if occurrence.is_some_and(|o| matches!(o.kind, "variable" | "parameter")) {
            None
        } else {
            self.named(self.file, index)
                .and_then(|d| self.documentation.get(&(d.file, d.span.start)))
        };
        let doc = doc.or_else(|| {
            occurrence
                .and_then(|o| o.symbol.as_ref())
                .and_then(|name| self.declarations.get(name))
                .or_else(|| self.named(self.file, index))
                .and_then(|d| d.builtin_doc.as_ref())
        });
        let ty = compact_generics(&ty);
        let contents = match doc {
            Some(doc) => json!({"kind":"markdown","value":format!("```mlc\n{ty}\n```\n\n{doc}")}),
            None => json!({"kind":"plaintext","value":ty}),
        };
        json!({"contents":contents,"range":positions::range(view.text,live.start,live.end)})
    }
    fn alias_kind(&self, name: &str) -> Option<&'static str> {
        let declaration = self.declarations.get(name);
        let target = declaration.and_then(|d| self.usings[d.file].get(name));
        let resolved = match target {
            Some(target) => self.declarations.get(target),
            None => declaration,
        };
        resolved
            .or_else(|| {
                let name = target.map(String::as_str).unwrap_or(name);
                self.declarations.get(&format!("{name}!"))
            })
            .map(|d| d.kind)
    }
    fn reflection_signature(&self, index: usize) -> Option<&'static str> {
        let tokens = &self.files[&self.file].lexed.tokens;
        let start = index.checked_sub(4)?;
        let path: String = tokens[start..=index]
            .iter()
            .map(|t| t.0.to_string())
            .collect();
        mlc_macros::reflection_signature(&path)
    }
    fn identifier_kind(&self, index: usize) -> &'static str {
        let file = &self.files[&self.file];
        let (token, span) = &file.lexed.tokens[index];
        if let Some((name, d)) = self
            .declarations
            .iter()
            .find(|(_, d)| d.file == self.file && d.span == *span)
        {
            return self.alias_kind(name).unwrap_or(d.kind);
        }
        if file.params.iter().any(|(_, p)| p.name_span == *span) {
            return "parameter";
        }
        let name = token.to_string();
        if file
            .generics
            .iter()
            .any(|(scope, g)| g.name == name && scope.start <= span.start && scope.end >= span.end)
        {
            return "typeParameter";
        }
        if !file
            .lexed
            .tokens
            .get(index + 1)
            .is_some_and(|t| t.0.to_string() == "::")
            && file.params.iter().any(|(scope, p)| {
                p.name == name && scope.start <= span.start && scope.end >= span.end
            })
        {
            return "parameter";
        }
        if let Some(d) = self.named(self.file, index) {
            if let Some((name, _)) = self
                .declarations
                .iter()
                .find(|(_, entry)| std::ptr::eq(*entry, d))
            {
                return self.alias_kind(name).unwrap_or(d.kind);
            }
            return d.kind;
        }
        let tokens = &file.lexed.tokens;
        if self.reflection_signature(index).is_some() {
            return "function";
        }
        if tokens
            .get(index + 1)
            .is_some_and(|t| t.0.to_string() == "!")
        {
            return "macro";
        }
        if index > 0
            && matches!(tokens[index - 1].0.to_string().as_str(), "." | "->")
            && tokens
                .get(index + 1)
                .is_some_and(|t| t.0.to_string() == "(")
        {
            return "method";
        }
        if highlight::primitive(&name) {
            return "type";
        }
        if file
            .lexed
            .tokens
            .get(index + 1)
            .is_some_and(|t| t.0.to_string() == "::")
        {
            return "namespace";
        }
        if let Some(o) = self.occurrence(self.file, span.start, span.end) {
            if let Some(symbol) = &o.symbol {
                if let Some(kind) = self.alias_kind(symbol) {
                    return kind;
                }
            }
            if o.span == *span
                || matches!(
                    o.kind,
                    "function"
                        | "macro"
                        | "method"
                        | "type"
                        | "class"
                        | "enum"
                        | "enumMember"
                        | "property"
                )
            {
                return o.kind;
            }
        }
        if file
            .lexed
            .tokens
            .get(index + 1)
            .is_some_and(|t| t.0.to_string() == "::")
        {
            return "namespace";
        }
        "variable"
    }
}

// Only shorten complete argument lists. A function type inside a list
// can contain an arrow, whose '>' does not close a generic argument.
fn compact_generics(text: &str) -> std::borrow::Cow<'_, str> {
    let mut depth = 0usize;
    let mut start = 0;
    let mut copied = 0;
    let mut out = String::new();
    for (i, ch) in text.char_indices() {
        match ch {
            '<' => {
                if depth == 0 {
                    start = i + 1;
                }
                depth += 1;
            }
            '>' if depth > 0 && !text[..i].ends_with('-') => {
                depth -= 1;
                if depth == 0 && text[start..i].chars().count() > 20 {
                    out.push_str(&text[copied..start]);
                    out.push_str("...");
                    copied = i;
                }
            }
            _ => {}
        }
    }
    if copied == 0 {
        return text.into();
    }
    out.push_str(&text[copied..]);
    out.into()
}

#[test]
fn generic_hover_limit_counts_characters_per_list() {
    assert_eq!(
        compact_generics(
            "func f(x: Box<一二三四五六七八九十一二三四五六七八九十>) -> Box<123456789012345678901>"
        ),
        "func f(x: Box<一二三四五六七八九十一二三四五六七八九十>) -> Box<...>"
    );
    assert_eq!(
        compact_generics("Map<func(i32)->Vec<i32>,i32> -> Vec<i32>"),
        "Map<...> -> Vec<i32>"
    );
}

fn source_signature(symbol: &TempFuncSymbol, text: &str) -> String {
    let type_text = |ty: &Option<Spanned<TempType>>| {
        ty.as_ref()
            .map(|(ty, span)| {
                text.get(span.start..span.end)
                    .filter(|source| !source.is_empty())
                    .map(mlc_semantic::ast::semantic::short_name)
                    .unwrap_or_else(|| ty.dump())
            })
            .unwrap_or_else(|| "?".into())
    };
    let generic = if symbol.generics.is_empty() {
        String::new()
    } else {
        format!(
            "<{}>",
            symbol
                .generics
                .iter()
                .map(|g| g.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let returns = symbol
        .return_type
        .as_ref()
        .map(|ty| format!(" -> {}", type_text(&Some(ty.clone()))))
        .unwrap_or_default();
    format!(
        "{}func {}{generic}({}){returns}",
        if symbol.constant { "const " } else { "" },
        symbol.name,
        symbol
            .params
            .iter()
            .map(|p| format!("{}: {}", p.name, type_text(&p.ty)))
            .collect::<Vec<_>>()
            .join(", ")
    )
}
fn documented_name(item: &TempGlobalStmt) -> Option<Span> {
    Some(match item {
        TempGlobalStmt::Func(f) => f.symbol.name_span,
        TempGlobalStmt::Interface(f) => f.symbol.name_span,
        TempGlobalStmt::MacroBinding(f) => f.symbol.name_span,
        TempGlobalStmt::MacroFunc(f) => f.name_span,
        TempGlobalStmt::Unit(u) => u.name_span,
        TempGlobalStmt::Enum(e) => e.name_span,
        TempGlobalStmt::Generic(g) => g.name_span,
        _ => return None,
    })
}

fn render_documentation(block: &DocBlock, text: &str) -> String {
    block
        .entries
        .iter()
        .filter_map(|entry| {
            let body = mlc_syntax::string_literal::decode(text.get(entry.text.into_range())?)?;
            let label = match entry.key {
                DocKey::Summary => return Some(body),
                DocKey::Param => "Parameter",
                DocKey::Generics => "Generic parameter",
                DocKey::Returns => "Returns",
                DocKey::Variant => "Variant",
                DocKey::Member => "Member",
            };
            Some(match entry.index {
                Some(index) => format!("**{label} @{index}** — {body}"),
                None => format!("**{label}** — {body}"),
            })
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub fn diagnostic_report(report: &Report, path: &Path, text: &str) -> Value {
    let canonical = path.canonicalize().ok();
    let document_uri = positions::uri(path);
    let mut items = vec![];
    for d in &report.diagnostics {
        let message = mlc_diagnostic::display_paths(&d.message);
        let (range, related) = if let Some(source) = &d.source {
            let source_path = Path::new(&source.file);
            let source_uri = positions::uri(source_path);
            if source_uri == document_uri
                || canonical.as_deref().is_some_and(|path| {
                    path == source_path
                        || source_path
                            .canonicalize()
                            .is_ok_and(|source| source == path)
                })
            {
                (
                    positions::range(&source.text, source.span.start, source.span.end),
                    None,
                )
            } else {
                (
                    positions::range(text, 0, 0),
                    Some(
                        json!([{"location":{"uri":source_uri,"range":positions::range(&source.text,source.span.start,source.span.end)},"message":message}]),
                    ),
                )
            }
        } else {
            (positions::range(text, 0, 0), None)
        };
        let mut item = json!({"range":range,"severity":if d.severity==mlc_diagnostic::Severity::Error{1}else{2},"source":"mlc","message":message});
        let mut related = related.unwrap_or_else(|| json!([]));
        for (note, location) in &d.related {
            related.as_array_mut().unwrap().push(json!({
                "location":{"uri":positions::uri(Path::new(&location.file)),
                    "range":positions::range(&location.text,location.span.start,location.span.end)},
                "message":mlc_diagnostic::display_paths(note)
            }));
        }
        if !related.as_array().unwrap().is_empty() {
            item["relatedInformation"] = related;
        }
        if !items.contains(&item) {
            items.push(item);
        }
    }
    json!({"kind":"full","items":items})
}
