//! Partition the line-oriented, non-debug IR emitted by mlc_codegen. This is
//! deliberately not a general LLVM parser. Unknown linkage, COMDAT or metadata
//! must keep the original module intact.
use std::collections::HashSet;

struct Function<'a> {
    definition: &'a str,
    signature: &'a str,
    owner: usize,
}

/// Read an MLC global identifier after '@'. LLVM accepts quoted and unquoted
/// spellings for the same name. Escaped identifiers require a real decoder.
fn symbol(text: &str) -> Option<&str> {
    if let Some(quoted) = text.strip_prefix('"') {
        let (name, _) = quoted.split_once('"')?;
        return (!name.contains('\\')).then_some(name);
    }
    let end = text
        .find(|c: char| !c.is_ascii_alphanumeric() && !"_.$-".contains(c))
        .unwrap_or(text.len());
    (end > 0).then_some(&text[..end])
}

pub(super) fn split(mut ir: &str, count: usize) -> Option<Vec<String>> {
    if count < 2 {
        return None;
    }
    let mut shared = String::new();
    let mut primary = String::new();
    let mut local = HashSet::new();
    let mut functions = Vec::new();
    while !ir.is_empty() {
        let (line, rest) = ir.split_once('\n').unwrap_or((ir, ""));
        let line = line.trim();
        if let Some(header) = line.strip_prefix("define ") {
            let signature = header.strip_suffix(" {")?;
            let (prefix, name) = signature.split_once('@')?;
            if !signature.ends_with(')') || signature.contains(" comdat") {
                return None;
            }
            // Each generated function ends with its own unindented brace.
            let end = rest.find("\n}")? + 2;
            let definition = &ir[..ir.len() - rest.len() + end];
            ir = &rest[end..];
            if !ir.is_empty() && !ir.starts_with(['\r', '\n']) {
                return None;
            }
            if prefix.starts_with("internal ") || prefix.starts_with("private ") {
                local.insert(symbol(name)?);
                primary.push_str(definition);
                primary.push('\n');
            } else {
                // Only ordinary definitions can be replaced by declarations.
                let first = prefix.split_whitespace().next()?;
                if !matches!(first, "void" | "ptr" | "float" | "double" | "{" | "<{")
                    && !first.starts_with(['%', '['])
                    && !first
                        .strip_prefix('i')
                        .is_some_and(|n| n.parse::<u32>().is_ok())
                {
                    return None;
                }
                functions.push(Function {
                    definition,
                    signature,
                    owner: 0,
                });
            }
            continue;
        }
        ir = rest;
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        let destination = if let Some(global) = line.strip_prefix('@') {
            let (_, rhs) = global.split_once(" = ")?;
            if rhs.starts_with("external ")
                || (rhs.starts_with("private unnamed_addr constant [")
                    && rhs.contains(" x i8] c\""))
            {
                &mut shared
            } else if rhs.starts_with("global ")
                || rhs.starts_with("constant ")
                || rhs.starts_with("internal ")
                || rhs.starts_with("private ")
            {
                // Keep storage and every direct user of that storage together.
                local.insert(symbol(global)?);
                &mut primary
            } else {
                return None;
            }
        } else if line.starts_with("target ")
            || line.starts_with("source_filename ")
            || line.starts_with("declare ")
            || (line.starts_with('%') && line.contains(" = type "))
        {
            &mut shared
        } else {
            return None;
        };
        destination.push_str(line);
        destination.push('\n');
    }

    let count = count.min(functions.len());
    if count < 2 {
        return None;
    }
    // Schedule the largest functions first. Only sort indices so emission order
    // within each unit stays deterministic and follows the original source.
    let mut weights = vec![0usize; count];
    weights[0] = primary.len();
    let mut movable = Vec::new();
    for (index, f) in functions.iter().enumerate() {
        let mut pinned = false;
        for usage in f.definition.split('@').skip(1) {
            if local.contains(symbol(usage)?) {
                pinned = true;
                break;
            }
        }
        if pinned {
            weights[0] += f.definition.len();
        } else {
            movable.push(index);
        }
    }
    movable.sort_by_key(|&i| std::cmp::Reverse(functions[i].definition.len()));
    for i in movable {
        let (owner, weight) = weights.iter_mut().enumerate().min_by_key(|(_, n)| **n)?;
        functions[i].owner = owner;
        *weight += functions[i].definition.len();
    }
    if weights[1] == 0 {
        return None;
    }
    let mut units = Vec::new();
    for (id, weight) in weights.into_iter().enumerate().take_while(|(_, w)| *w > 0) {
        let mut unit = String::with_capacity(shared.len() + weight);
        unit.push_str(&shared);
        if id == 0 {
            unit.push_str(&primary);
        }
        for f in &functions {
            if id == f.owner {
                unit.push_str(f.definition);
            } else {
                unit.push_str("declare ");
                unit.push_str(f.signature);
            }
            unit.push('\n');
        }
        units.push(unit);
    }
    Some(units)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserve_cross_calls_and_local_storage() {
        let ir = r#"target triple = "x86_64-pc-windows-gnu"
  @".str" = private unnamed_addr constant [1 x i8] c"X"
declare void @external(ptr)
define void @"m::foo"(ptr nonnull %p) {
  call void @external(ptr @".str")
  call void @bar()
  ret void
}
define void @bar() {
  store i1 true, ptr @done
  ret void
}
@"done" = internal global i1 false
"#;
        let shards = split(ir, 8).unwrap();
        assert_eq!(shards.len(), 2);
        assert!(shards[0].contains("define void @bar()"));
        assert!(shards[0].contains("declare void @\"m::foo\"(ptr nonnull %p)"));
        assert!(shards[1].contains("declare void @bar()"));
        assert!(!shards[1].contains("done"));
        for shard in shards {
            assert_eq!(shard.matches("define ").count(), 1);
            assert!(shard.contains("private unnamed_addr constant"));
            assert!(shard.contains("declare void @external(ptr)"));
        }
    }

    #[test]
    fn unsupported_modules_and_single_worker_keep_original() {
        let ir = "define void @f() {\n  ret void\n}\ndefine void @g() {\n  ret void\n}";
        assert!(split(ir, 1).is_none());
        assert_eq!(split(ir, 2).unwrap().len(), 2);
        for prefix in ["!0 = !{}\n", "$f = comdat any\n", "module asm \"x\"\n"] {
            assert!(split(&format!("{prefix}{ir}"), 2).is_none());
        }
        assert!(split(&ir.replace("define ", "define linkonce_odr "), 2).is_none());
    }
}
