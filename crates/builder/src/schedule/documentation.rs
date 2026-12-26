use crate::plan::{Target, TargetInput};
use mlc_syntax::parser::{
    documentation::DocKey,
    out::{TempGlobalStmt, TempInterfaceSymbol},
};
use serde::Serialize;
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

#[derive(Serialize)]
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
            let (kind, name, owner) = match item {
                TempGlobalStmt::MacroFunc(f) => ("macro", &f.name, None),
                TempGlobalStmt::Generic(g) => ("generic", &g.name, None),
                TempGlobalStmt::Enum(e) => ("enum", &e.name, None),
                TempGlobalStmt::Func(f) => ("func", &f.symbol.name, None),
                TempGlobalStmt::Interface(f) => {
                    ("interface", &f.symbol.name, interface_owner(&f.symbol))
                }
                TempGlobalStmt::MacroBinding(f) => {
                    ("interface", &f.symbol.name, interface_owner(&f.symbol))
                }
                TempGlobalStmt::Unit(unit) => (
                    if unit.is_union { "union" } else { "unit" },
                    &unit.name,
                    None,
                ),
                _ => unreachable!("documented declaration validated by parser"),
            };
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
