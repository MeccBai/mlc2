//! Driver contracts are host-only. Only parsed declarations enter the target graph.
use mlc_builder::{
    artifacts::{self, cache, content_hash, semantic_hash},
    driver,
    frontend::{Mode, Pipeline},
    paths::{HOST_TRIPLET, PathResolver},
    plan::{BuildPlan, TargetInput},
    project::TargetKind,
};
use mlc_ctfe::{ExecutionEngine, HostCall, Options};
use mlc_diagnostic::{Diagnostic, Report};
use mlc_syntax::parser::out::{TempGlobalStmt as Item, *};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize)]
struct Contract {
    target: String,
    host: String,
    build: u32,
    entry: String,
    attributes: BTreeSet<String>,
    params: Vec<driver::immediate::Type>,
    output: String,
    implementation: String,
}
fn options(paths: &PathResolver, show_output: bool) -> Options {
    Options {
        cache_root: paths.build_root.join("driver-cache"),
        max_time: paths.ctfe_max_time,
        show_output,
    }
}

fn digest(path: &Path) -> Result<String, String> {
    std::fs::read(path)
        .map(|b| content_hash(&b))
        .map_err(|e| format!("{}: {e}", path.display()))
}

pub(super) fn compile(
    mut plan: BuildPlan,
    paths: &PathResolver,
    name: &str,
    library: Option<&Path>,
    show: bool,
) -> Result<(), Report> {
    let usings = plan.visible_usings(plan.entry);
    let target = &mut plan.targets[plan.entry.0];
    let TargetInput::Source { module, .. } = &mut target.input else {
        return Err("Expected a Driver source Entry".into());
    };
    let mut attributes = BTreeSet::new();
    module.retain(|(item, _)| {
        if let Item::DriverAttribute(a) = item {
            attributes.insert(a.clone());
            false
        } else {
            true
        }
    });
    let (item, span) = module
        .iter_mut()
        .find(|(i, _)| matches!(i, Item::Driver(_)))
        .ok_or("Missing Driver entry")?;
    let Item::Driver(f) = item else {
        unreachable!()
    };
    let entry = f.symbol.name.clone();
    let resolve = |p: &TempPath| {
        let raw = p.segments.join("::");
        let key = if p.segments.len() == 1 {
            format!("{}::{raw}", target.module_name)
        } else {
            raw.clone()
        };
        usings.get(&key).cloned().unwrap_or(raw)
    };
    let reflection = |p: &TempPath| {
        resolve(p)
            .strip_prefix("std::reflection::")
            .map(str::to_owned)
            .ok_or_else(|| format!("Expected std::reflection type, found {}", resolve(p)))
    };
    let Some((TempType::Generic { base, args }, _)) = &f.symbol.return_type else {
        return Err("Driver must return std::reflection::Code<T>".into());
    };
    if reflection(base)? != "Code" {
        return Err("Driver must return std::reflection::Code<T>".into());
    }
    let [(TempType::Path(result), _)] = args.as_slice() else {
        return Err("Expected one Driver output type".into());
    };
    let output = reflection(result)?;
    if !matches!(
        output.as_str(),
        "Module"
            | "Function"
            | "Interface"
            | "Unit"
            | "Union"
            | "Enum"
            | "Generic"
            | "Resource"
            | "Global"
            | "Using"
    ) {
        return Err(format!("Invalid Driver output {output}").into());
    }
    let inputs = f.symbol.params.clone();
    *item = Item::Func(f.clone());
    let at = *span;
    let params = inputs
        .iter()
        .map(|param| {
            let (ty, _) = param
                .ty
                .as_ref()
                .ok_or("Driver inputs require explicit types")?;
            driver::immediate::schema(&plan, ty)
        })
        .collect::<Result<Vec<_>, String>>()?;
    let wrapper = mlc_ctfe::driver_bridge::source(&entry, &params)?;
    let generated =
        driver::generated::parse(&wrapper, "Function", HOST_TRIPLET, &paths.build_root, at)?;
    let TargetInput::Source { module, .. } = &mut plan.targets[plan.entry.0].input else {
        unreachable!()
    };
    module.extend(generated);
    let mut modules = Pipeline::load(&plan, HOST_TRIPLET)?;
    Pipeline::expand(&plan, &mut modules, Mode::Compile)?;
    let executor = mlc_ctfe::Executor::new(
        plan,
        modules,
        options(paths, show),
        super::frontend::host_services(),
    );
    executor.build_driver(&entry, library)?;
    let Some(library) = library else {
        return Ok(());
    };
    let contract = Contract {
        target: name.into(),
        entry,
        host: HOST_TRIPLET.into(),
        build: artifacts::FORMAT_VERSION,
        attributes,
        params,
        output,
        implementation: digest(library)?,
    };
    cache::write(&library.with_extension("sym"), &contract)?;
    Ok(())
}

struct Provider {
    library: PathBuf,
    contract: Contract,
}
impl Provider {
    fn load(name: &str, library: &Path) -> Result<Self, String> {
        let path = library.with_extension("sym");
        let contract: Contract = cache::read(&path)?
            .ok_or_else(|| format!("Invalid Driver contract {}", path.display()))?;
        if contract.host != HOST_TRIPLET
            || contract.target != name
            || contract.build != artifacts::FORMAT_VERSION
            || digest(library)? != contract.implementation
        {
            return Err(format!(
                "Incompatible or damaged Driver {name} for {HOST_TRIPLET}"
            ));
        }
        Ok(Self {
            library: library.to_owned(),
            contract,
        })
    }
}

type Providers = BTreeMap<String, Provider>;
// A single execution may feed multiple call sites. Only the syntax locations
// are site-specific; neither the wire request nor host cache key includes them.
#[derive(Clone)]
struct Expansion {
    source: String,
    at: Span,
    module: TempModule,
}
struct Invocation<'a> {
    engine: &'a ExecutionEngine<Expansion>,
    providers: &'a Providers,
    imports: BTreeSet<String>,
    module: &'a TempModule,
    source: &'a str,
    file: &'a Path,
    owner: &'a str,
    usings: &'a mlc_semantic::ast::symbols::UsingTable,
    paths: &'a PathResolver,
}
impl Invocation<'_> {
    fn provider(&self, name: &str) -> Result<&Provider, String> {
        if !self.imports.contains(name) {
            return Err(format!("Driver {name} requires an explicit import"));
        }
        self.providers
            .get(name)
            .filter(|_| self.paths.is_driver_import(self.file, name))
            .ok_or_else(|| format!("Missing Driver requirement {name}"))
    }
    fn attributes(&self, item: &Item) -> Result<(), String> {
        let mut error = None;
        driver::visit_attributes(item, |attrs| {
            for attr in attrs {
                let name = attr.split('(').next().unwrap();
                if let Some((target, short)) = name.split_once("::")
                    && !self
                        .provider(target)
                        .is_ok_and(|p| p.contract.attributes.contains(short))
                {
                    error = Some(format!("Unknown Driver attribute {name}"));
                }
            }
        });
        error.map_or(Ok(()), Err)
    }
    fn execute(&self, call: &TempInject, at: Span) -> Result<TempModule, String> {
        let provider = self.provider(&call.target)?;
        let c = &provider.contract;
        if c.entry != call.entry {
            return Err(format!(
                "Unknown Driver entry {}::{}",
                call.target, call.entry
            ));
        }
        if c.params.len() != call.args.len() {
            return Err(format!(
                "Expected {} Driver arguments, got {}",
                c.params.len(),
                call.args.len()
            ));
        }
        let mut args = vec![];
        for ((arg, _), expected) in call.args.iter().zip(&c.params) {
            let bytes = match arg {
                TempInjectArg::CodeOf(p) => {
                    if !self.imports.contains("std::meta") {
                        return Err("code_of requires import std::meta".into());
                    }
                    let driver::immediate::Type::Reflection(expected) = expected else {
                        return Err("code_of requires a reflection parameter".into());
                    };
                    driver::reflection::reflect(
                        self.module,
                        self.source,
                        self.owner,
                        &p.segments.join("::"),
                        &c.target,
                        expected,
                        self.usings,
                    )?
                }
                TempInjectArg::Value(expr) => driver::immediate::encode(expr, expected)?,
            };
            args.extend(bytes);
        }
        let identity = semantic_hash(&(c, &self.paths.triplet))?;
        let cache_root = &self.paths.build_root;
        let result = self.engine.execute(
            HostCall {
                library: &provider.library,
                entry: "__mlc_driver_binary",
                identity: &identity,
                implementation: &c.implementation,
                args: &args,
                scratch: 0,
            },
            |b| {
                let parsed = std::str::from_utf8(b)
                    .map_err(|e| e.to_string())
                    .and_then(|s| {
                        let module = driver::generated::parse(
                            s,
                            &c.output,
                            &self.paths.triplet,
                            cache_root,
                            at,
                        )?;
                        Ok(Expansion {
                            source: s.to_owned(),
                            at,
                            module,
                        })
                    });
                parsed.map(Some)
            },
        )?;
        let expansion = &result.value;
        let items = if at == expansion.at {
            expansion.module.clone()
        } else {
            driver::generated::parse(
                &expansion.source,
                &c.output,
                &self.paths.triplet,
                cache_root,
                at,
            )?
        };
        for (item, _) in &items {
            self.attributes(item)?;
        }
        Ok(items)
    }
}

pub(super) fn prepare(
    plan: &mut BuildPlan,
    paths: &PathResolver,
    kind: TargetKind,
    show: bool,
) -> Result<(), Report> {
    if paths.drivers.is_empty() {
        return driver::validate_target(plan, kind);
    }
    driver::validate_placement(plan, kind, true)?;
    let providers = paths
        .drivers
        .iter()
        .map(|(name, path)| Ok((name.clone(), Provider::load(name, path)?)))
        .collect::<Result<Providers, String>>()?;
    let engine = ExecutionEngine::new(options(paths, show), crate::output::ctfe_output);
    // Snapshot before appending anything, including aliases from earlier files.
    let aliases = plan
        .targets
        .iter()
        .map(|t| match &t.input {
            TargetInput::Source { module, .. }
                if module.iter().any(|(i, _)| matches!(i, Item::Inject(_))) =>
            {
                Some(plan.visible_usings(t.id))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    for (target, visible) in plan.targets.iter_mut().zip(&aliases) {
        let TargetInput::Source {
            module,
            text,
            generated,
            ..
        } = &mut target.input
        else {
            continue;
        };
        let imports = module
            .iter()
            .filter_map(|(i, _)| {
                if let Item::Import(d) = i {
                    Some(d.path().join("::"))
                } else {
                    None
                }
            })
            .collect();
        let scope = Invocation {
            engine: &engine,
            providers: &providers,
            imports,
            module,
            source: text,
            file: &target.file,
            owner: &target.module_name,
            usings: visible.as_ref().unwrap_or(&target.usings),
            paths,
        };
        let report = |msg: String, at: Span| {
            Report::new(vec![Diagnostic::error(msg).at(
                target.file.to_string_lossy(),
                text.as_str(),
                at.start..at.end,
            )])
        };
        let mut calls = vec![];
        for (item, span) in module.iter() {
            scope.attributes(item).map_err(|e| report(e, *span))?;
            if let Item::Inject(call) = item {
                calls.push((call, *span));
            }
        }
        let results = calls
            .par_iter()
            .map(|(call, at)| {
                scope.execute(call, *at).map_err(|e| {
                    report(format!("inject {}::{}#: {e}", call.target, call.entry), *at)
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let items = results.into_iter().flatten().collect();
        if !calls.is_empty() {
            driver::index::publish(paths, &target.file, text, module, &items)?;
        }
        driver::index::append(module, generated, items, paths, &target.file);
    }
    plan.expand_usings()
}
