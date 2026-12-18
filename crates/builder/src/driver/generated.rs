//! Generated declarations are ordinary syntax, but their diagnostic location
//! is the inject expression. Bind tokens before parsing so nested expressions,
//! identifiers, attributes and types all inherit the same source location.
use crate::artifacts::{self, cache};
use mlc_syntax::{
    lexer::{self, Span},
    parser::{
        self,
        out::{TempGlobalStmt as Item, TempModule},
    },
};
use std::{path::Path, sync::Mutex};

pub fn parse(
    source: &str,
    expected: &str,
    triplet: &str,
    cache_root: &Path,
    at: Span,
) -> Result<TempModule, String> {
    // Position is part of the cheap parse cache only. Moving an inject never
    // invalidates the expensive host result, nor reuses obsolete spans.
    let digest = artifacts::content_hash(&artifacts::to_binary(&(
        triplet, expected, source, at.start, at.end,
    ))?);
    let path = cache_root
        .join(".syntax")
        .join(artifacts::FORMAT_VERSION.to_string())
        .join("driver")
        .join(&digest);
    static LOCKS: [Mutex<()>; 256] = [const { Mutex::new(()) }; 256];
    let bucket = u8::from_str_radix(&digest[..2], 16).unwrap();
    let _guard = LOCKS[bucket as usize].lock().unwrap();
    if let Some(module) = cache::read(&path)? {
        return Ok(module);
    }

    let mut lexed = lexer::tokenize(source).map_err(|e| e.message())?;
    for (_, span) in &mut lexed.tokens {
        *span = at;
    }
    let (module, _, errors) = mlc_syntax::stack::with_source(Path::new("inject"), || {
        parser::parse_filtered(&lexed.tokens, at.end, |attrs| {
            crate::target_filter::matches(triplet, attrs)
        })
    });
    if !errors.is_empty() {
        return Err(errors
            .iter()
            .map(parser::diagnostic::message)
            .collect::<Vec<_>>()
            .join("\n"));
    }
    let module = module.ok_or("Missing generated module")?;
    for (item, _) in &module {
        let kind = match item {
            Item::Import(_) => return Err("Driver output cannot contain import".into()),
            Item::Driver(_) | Item::DriverAttribute(_) => {
                return Err("Driver output cannot declare a driver or attribute".into());
            }
            Item::Inject(_) => return Err("Driver output cannot contain inject".into()),
            Item::Unit(u) if u.resource.is_some() => "Resource",
            Item::Unit(u) if u.is_union => "Union",
            Item::Unit(_) => "Unit",
            Item::Func(_) => "Function",
            Item::Variable(_) => "Global",
            Item::Interface(_) => "Interface",
            Item::Using(_) => "Using",
            Item::Generic(_) => "Generic",
            Item::Enum(_) => "Enum",
            Item::MacroFunc(_) | Item::MacroUnit(_) | Item::MacroBinding(_) => {
                if expected != "Module" {
                    return Err("Generated macros require Code<Module>".into());
                }
                continue;
            }
        };
        if expected != "Module" && kind != expected {
            return Err(format!("Expected Code<{expected}>, found {kind}"));
        }
    }
    if expected != "Module" && module.len() != 1 {
        return Err(format!("Code<{expected}> requires exactly one declaration"));
    }
    cache::write(&path, &module)?;
    Ok(module)
}

#[cfg(test)]
mod tests {
    use super::*;
    const HOST: &str = "x86_64-pc-windows-msvc";

    #[test]
    fn cached_output_tracks_nested_locations_and_target() {
        let root = tempfile::tempdir().unwrap();
        let source = "#[os(windows)]# unit Name { pub member:i32; };";
        for start in [300, 300, 5] {
            let at = Span::from(start..start + 8);
            let m = parse(source, "Module", HOST, root.path(), at).unwrap();
            let [(Item::Unit(u), span)] = m.as_slice() else {
                panic!()
            };
            assert_eq!(*span, at);
            assert_eq!(u.name_span, at);
            assert_eq!(u.members[0].ty.1, at);
            assert_eq!(u.members[0].name_span, at);
            assert!(
                parse(
                    source,
                    "Module",
                    "x86_64-unknown-linux-gnu",
                    root.path(),
                    at
                )
                .unwrap()
                .is_empty()
            );
        }
    }

    #[test]
    fn rejects_invalid_driver_output_before_publication() {
        let root = tempfile::tempdir().unwrap();
        let parse = |src, kind| parse(src, kind, HOST, root.path(), (1..5).into());
        for src in [
            "import other;",
            "inject x::y#();",
            "export attribute token;",
            "export driver func f()->Code<Module>{return x;}",
            "unit Unfinished {",
        ] {
            assert!(parse(src, "Module").is_err(), "{src}");
        }
        assert!(parse("unit A {}; unit B {};", "Unit").is_err());
        assert!(parse("unit A {};", "Function").is_err());
        assert!(parse("", "Function").is_err());
        assert!(std::fs::read_dir(root.path()).unwrap().next().is_none());
        assert!(parse("", "Module").unwrap().is_empty());
        assert_eq!(parse("unit A {}; unit B {};", "Module").unwrap().len(), 2);
        assert_eq!(parse("func f() {}", "Function").unwrap().len(), 1);
    }
}
