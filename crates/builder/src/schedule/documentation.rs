use crate::plan::{Target, TargetInput};
use mlc_syntax::parser::out::Span;
use mlc_syntax::parser::{
    documentation::DocKey,
    out::{TempGlobalStmt, TempInterfaceSymbol},
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{ErrorKind, Write},
    path::Path,
};

#[derive(Serialize)]
struct ModuleDocs<'a> {
    version: u32,
    module: &'a str,
    declarations: Vec<Declaration<'a>>,
}

#[derive(Serialize)]
struct Declaration<'a> {
    kind: &'static str,
    name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    owner: Option<String>,
    entries: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    key: DocKey,
    #[serde(skip_serializing_if = "Option::is_none")]
    index: Option<usize>,
    text: String,
}

fn interface_owner(symbol: &TempInterfaceSymbol) -> Option<String> {
    let (owner, _) = symbol.owner.as_ref()?;
    let name = owner.segments.join("::");
    if symbol.owner_args.is_empty() {
        Some(name)
    } else {
        let args = symbol
            .owner_args
            .iter()
            .map(|(ty, _)| ty.dump())
            .collect::<Vec<_>>();
        Some(format!("{name}<{}>", args.join(",")))
    }
}

pub(super) fn encode(target: &Target) -> Result<Option<Vec<u8>>, String> {
    let TargetInput::Source {
        text, module, docs, ..
    } = &target.input
    else {
        unreachable!("only source modules produce documentation");
    };
    let declarations: Vec<_> = module
        .iter()
        .filter_map(|(item, span)| {
            let block = docs.get(docs.id(*span)?);
            let (kind, name, owner) = identity(item)?;
            let entries = block
                .entries
                .iter()
                .map(|entry| Entry {
                    key: entry.key,
                    index: entry.index,
                    text: mlc_syntax::string_literal::decode(&text[entry.text.into_range()])
                        .expect("validated documentation string"),
                })
                .collect();
            Some(Declaration {
                kind,
                name,
                owner,
                entries,
            })
        })
        .collect();

    if declarations.is_empty() {
        return Ok(None);
    }
    serde_json::to_vec(&ModuleDocs {
        version: 1,
        module: &target.module_name,
        declarations,
    })
    .map(Some)
    .map_err(|e| e.to_string())
}

pub(super) fn publish(target: &Target, manifest: &Path) -> Result<(), String> {
    let path = manifest.with_extension(mlc_manifest::DOC_EXTENSION);
    let report = |error: std::io::Error| format!("{}: {error}", path.display());
    let Some(bytes) = encode(target)? else {
        return match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(report(error)),
        };
    };
    match fs::read(&path) {
        Ok(current) if current == bytes => return Ok(()),
        Ok(_) => (),
        Err(error) if error.kind() == ErrorKind::NotFound => (),
        Err(error) => return Err(report(error)),
    }
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().expect("manifest parent"))
        .map_err(&report)?;
    temp.write_all(&bytes).map_err(&report)?;
    temp.persist(&path).map_err(|error| report(error.error))?;
    Ok(())
}

fn identity(item: &TempGlobalStmt) -> Option<(&'static str, &str, Option<String>)> {
    Some(match item {
        TempGlobalStmt::MacroFunc(f) => ("macro", &f.name, None),
        TempGlobalStmt::Generic(g) => ("generic", &g.name, None),
        TempGlobalStmt::Enum(e) => ("enum", &e.name, None),
        TempGlobalStmt::Func(f) => ("func", &f.symbol.name, None),
        TempGlobalStmt::Interface(f) => ("interface", &f.symbol.name, interface_owner(&f.symbol)),
        TempGlobalStmt::MacroBinding(f) => {
            ("interface", &f.symbol.name, interface_owner(&f.symbol))
        }
        TempGlobalStmt::Unit(unit) => (
            if unit.is_union { "union" } else { "unit" },
            &unit.name,
            None,
        ),
        _ => return None,
    })
}

pub fn documented_name(item: &TempGlobalStmt) -> Option<Span> {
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

use crate::plan::BuildPlan;
use mlc_diagnostic::Diagnostic;
use mlc_semantic::ast::semantic::Occurrence;
use std::collections::{HashMap, HashSet};

#[derive(Deserialize)]
struct PublishedDocs {
    module: String,
    declarations: Vec<PublishedDeclaration>,
}
#[derive(Deserialize)]
struct PublishedDeclaration {
    kind: String,
    name: String,
    owner: Option<String>,
    entries: Vec<Entry>,
}

#[derive(Default)]
pub struct DocLint {
    warnings: HashMap<(usize, usize), std::sync::Arc<[String]>>,
}

impl DocLint {
    pub fn collect(plan: &BuildPlan) -> Result<Self, String> {
        let mut lint = Self::default();
        let checks = plan.check_config;
        if !checks.deprecated && !checks.unstable {
            return Ok(lint);
        }
        for t in &plan.targets {
            match &t.input {
                TargetInput::Source {
                    text, module, docs, ..
                } => {
                    for (item, span) in module {
                        let Some(id) = docs.id(*span) else { continue };
                        let entries = &docs.get(id).entries;
                        if !entries
                            .iter()
                            .any(|e| matches!(e.key, DocKey::Deprecated | DocKey::Unstable))
                        {
                            continue;
                        }
                        lint.add(
                            t.id.0,
                            span.start,
                            documented_name(item).unwrap().start,
                            checks,
                            entries.iter().map(|e| {
                                (
                                    e.key,
                                    mlc_syntax::string_literal::decode(&text[e.text.into_range()])
                                        .unwrap(),
                                )
                            }),
                        );
                    }
                }
                TargetInput::Declaration(a) => {
                    let path = a.path.with_extension(mlc_manifest::DOC_EXTENSION);
                    let bytes = match fs::read(&path) {
                        Ok(b) => b,
                        Err(e) if e.kind() == ErrorKind::NotFound => continue,
                        Err(e) => return Err(format!("{}: {e}", path.display())),
                    };
                    let docs: PublishedDocs = serde_json::from_slice(&bytes)
                        .map_err(|e| format!("{}: {e}", path.display()))?;
                    if docs.module != t.module_name {
                        return Err(format!(
                            "Documentation module mismatch in {}",
                            path.display()
                        ));
                    }
                    let mut by_name: HashMap<_, _> = docs
                        .declarations
                        .into_iter()
                        .filter(|d| {
                            d.entries
                                .iter()
                                .any(|e| matches!(e.key, DocKey::Deprecated | DocKey::Unstable))
                        })
                        .map(|d| ((d.kind, d.name, d.owner), d.entries))
                        .collect();
                    if by_name.is_empty() {
                        continue;
                    }
                    for (item, span) in TargetInput::declaration_module(a) {
                        let Some((kind, name, owner)) = identity(&item) else {
                            continue;
                        };
                        if let Some(entries) =
                            by_name.remove(&(kind.to_owned(), name.to_owned(), owner))
                        {
                            lint.add(
                                t.id.0,
                                span.start,
                                documented_name(&item).unwrap().start,
                                checks,
                                entries.into_iter().map(|e| (e.key, e.text)),
                            );
                        }
                    }
                }
                TargetInput::Builtin(_) => {}
            }
        }
        Ok(lint)
    }

    fn add(
        &mut self,
        id: usize,
        start: usize,
        name: usize,
        checks: crate::project::CheckConfig,
        entries: impl Iterator<Item = (DocKey, String)>,
    ) {
        let fields: HashMap<_, _> = entries.collect();
        let mut messages = Vec::new();
        if checks.deprecated
            && let Some(reason) = fields.get(&DocKey::Deprecated)
        {
            let mut message = format!("Deprecated API: {reason}");
            if let Some(next) = fields.get(&DocKey::Replacement) {
                message.push_str(&format!("\n  help: {next}"));
            }
            messages.push(message);
        }
        if checks.unstable
            && let Some(reason) = fields.get(&DocKey::Unstable)
        {
            messages.push(format!("Unstable API: {reason}"));
        }
        if messages.is_empty() {
            return;
        }
        let shared: std::sync::Arc<[String]> = messages.into();
        self.warnings.insert((id, start), shared.clone());
        self.warnings.insert((id, name), shared);
    }

    pub fn is_empty(&self) -> bool {
        self.warnings.is_empty()
    }

    pub fn check(&self, target: &Target, uses: &[Occurrence]) -> Vec<Diagnostic> {
        let TargetInput::Source { text, .. } = &target.input else {
            return vec![];
        };
        let mut source = None;
        let mut seen = HashSet::new();
        let mut result = Vec::new();
        for site in uses {
            let Some((file, def)) = site.definition else {
                continue;
            };
            let key = (file.target_index(), def.start);
            let Some(messages) = self.warnings.get(&key) else {
                continue;
            };
            if target.id.0 == key.0 && site.span.start == def.start {
                continue;
            }
            for message in messages.iter() {
                if seen.insert((site.span.start, site.span.end, message)) {
                    let text =
                        source.get_or_insert_with(|| std::sync::Arc::<str>::from(text.as_str()));
                    result.push(Diagnostic::warning(message.clone()).at(
                        target.file.to_string_lossy(),
                        text.clone(),
                        site.span.into_range(),
                    ));
                }
            }
        }
        result
    }
}
