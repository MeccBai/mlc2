//! Enum specializations are declarations in the implementing module. Selection
//! happens in the caller's visible imports, before ordinary instance ownership.
use super::{
    Config,
    config::FileId,
    const_generic::invalid,
    symbols::{PackageSymbolTable, Resolution},
    types::CompileType,
};
use crate::ast::symbols::SymbolLookup;
use crate::parser::out::*;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq, Eq)]
struct Primary {
    name: String,
    full: String,
    exported: bool,
    bounds: Vec<String>,
    enums: Vec<String>,
    signature: Option<(
        bool,
        super::contract::Contract,
        Vec<(bool, String)>,
        Option<String>,
    )>,
}
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Key {
    primary: String,
    variants: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Implementation {
    pub file: FileId,
    pub name: String,
    pub full: String,
    exported: bool,
}
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Table {
    templates: HashMap<String, Primary>,
    visible: HashMap<Key, Implementation>,
}

fn canonical(c: &Config, s: &dyn SymbolLookup, name: &str) -> String {
    s.using_target(c, name).unwrap_or_else(|| {
        if name.contains("::") {
            name.to_owned()
        } else {
            c.symbol_name(name)
        }
    })
}
fn enum_name(
    c: &Config,
    s: &dyn SymbolLookup,
    path: &TempPath,
    local: &HashMap<String, Vec<String>>,
    variant: Option<&str>,
) -> Option<String> {
    let name = path.segments.join("::");
    let full = canonical(c, s, &name);
    let variants = if let Some(v) = local.get(&full) {
        v
    } else {
        let id = s.named_type(c, &name)?;
        let CompileType::Enum(e) = s.get_type(id).unqualified(s) else {
            return None;
        };
        return variant
            .is_none_or(|v| e.variants.iter().any(|n| n == v))
            .then(|| e.name.clone());
    };
    variant
        .is_none_or(|v| variants.iter().any(|n| n == v))
        .then_some(full)
}
fn canonical_variant(e: &super::types::EnumType, index: usize) -> &str {
    let index = e
        .values
        .get(index)
        .and_then(|v| e.values.iter().position(|x| x == v))
        .unwrap_or(index);
    &e.variants[index]
}

fn variant(
    c: &Config,
    s: &dyn SymbolLookup,
    p: &TempPath,
    local: &HashMap<String, Vec<String>>,
    expected: &str,
) -> Option<String> {
    // Once declarations exist, share the ordinary enum resolver. Equal
    // discriminants select the same implementation even through aliases.
    if let Ok(v) = s.enum_value(c, p) {
        let CompileType::Enum(e) = s.get_type(v.enum_type).unqualified(s) else {
            return None;
        };
        if e.name != expected {
            return None;
        }
        return Some(canonical_variant(e, v.value).to_owned());
    }
    if let [name] = p.segments.as_slice() {
        if let Some((id, value)) = c.const_arguments().get(name)
            && let CompileType::Enum(e) = s.get_type(*id).unqualified(s)
            && e.name == expected
        {
            return e
                .values
                .iter()
                .position(|v| v == value)
                .map(|i| e.variants[i].clone());
        }
        if let Some(target) = s.using_target(c, name) {
            let path = TempPath {
                segments: target.split("::").map(str::to_owned).collect(),
            };
            if path.segments.len() > 1 {
                return variant(c, s, &path, local, expected);
            }
        }
        return None;
    }
    let (last, base) = p.segments.split_last()?;
    if base.is_empty() {
        return None;
    }
    let owner = enum_name(
        c,
        s,
        &TempPath {
            segments: base.to_vec(),
        },
        local,
        Some(last),
    )?;
    (owner == expected).then(|| last.clone())
}

// Compare type syntax after resolving names in each declaration's own namespace.
// Positions, rather than parameter spellings, identify type variables.
fn shape(c: &Config, s: &dyn SymbolLookup, args: &[TempGenericParam], ty: &TempType) -> String {
    let path = |p: &TempPath| {
        let name = p.segments.join("::");
        if let Some(i) = args.iter().position(|a| a.name == name) {
            return format!("#{}", i);
        }
        if s.local_type(&name).is_some() || name == "str" {
            return name;
        }
        canonical(c, s, &name)
    };
    let nested = |t: &Spanned<TempType>| shape(c, s, args, &t.0);
    match ty {
        TempType::Path(p) => path(p),
        TempType::Generic { base, args: items } => format!(
            "{}<{}>",
            path(base),
            items.iter().map(nested).collect::<Vec<_>>().join(",")
        ),
        TempType::Associated(_, t) => nested(t),
        TempType::Reference { inner, mutable } => format!("ref{mutable}:{}", nested(inner)),
        TempType::Resource { inner } => format!("res:{}", nested(inner)),
        TempType::Array { element, length } => format!("[{}:{length}]", nested(element)),
        TempType::Function {
            params,
            returns,
            variadic,
        } => format!(
            "fn{variadic}{:?}({})->{}",
            super::contract::Contract::new(
                params.iter().map(|t| &t.0),
                returns.as_deref().map(|t| &t.0)
            ),
            params.iter().map(nested).collect::<Vec<_>>().join(","),
            returns.as_deref().map(nested).unwrap_or_default()
        ),
        _ => ty.dump(),
    }
}
fn bounds(c: &Config, s: &dyn SymbolLookup, args: &[TempGenericParam]) -> Vec<String> {
    args.iter()
        .map(|a| {
            a.constraint
                .as_ref()
                .map(|(p, _)| {
                    shape(
                        c,
                        s,
                        args,
                        &TempType::Generic {
                            base: p.clone(),
                            args: a.constraint_args.clone(),
                        },
                    )
                })
                .unwrap_or_default()
        })
        .collect()
}
fn signature(
    c: &Config,
    s: &dyn SymbolLookup,
    f: &TempFuncSymbol,
) -> (
    bool,
    super::contract::Contract,
    Vec<(bool, String)>,
    Option<String>,
) {
    let ty = |t: &Spanned<TempType>| shape(c, s, &f.generics, &t.0);
    (
        f.constant,
        super::contract::Contract::signature(&f.params, f.return_type.as_ref().map(|t| &t.0), None),
        f.params
            .iter()
            .map(|p| (p.environment, p.ty.as_ref().map(ty).unwrap_or_default()))
            .collect(),
        f.return_type.as_ref().map(ty),
    )
}

pub(crate) fn prepare(
    c: &mut Config,
    package: &mut PackageSymbolTable,
    module: &mut TempModule,
    exports: &mut HashSet<String>,
) {
    let id = c.file_id();
    let mut table = Table::default();
    let mut primaries = Vec::new();
    let mut imports = package
        .resolve_scope(id)
        .imports
        .into_iter()
        .collect::<Vec<_>>();
    imports.sort_by_key(|f| f.index());
    for file in imports {
        if file == id {
            continue;
        }
        let Some(source) = package.file(file) else {
            continue;
        };
        primaries.extend(
            source
                .specializations
                .templates
                .values()
                .filter(|p| p.exported)
                .cloned(),
        );
        for (key, imp) in &source.specializations.visible {
            if imp.file == file
                && imp.exported
                && table.visible.insert(key.clone(), imp.clone()).is_some()
            {
                invalid(
                    c,
                    &format!(
                        "Conflicting visible specializations of {} for {}",
                        key.primary,
                        key.variants.join(", ")
                    ),
                    module.first().map(|x| x.1).unwrap_or_else(|| (0..0).into()),
                );
                return;
            }
        }
    }
    let mut s = package.resolve_context(id);
    if primaries.is_empty()
        && !module.iter().any(|(item, _)| match item {
            TempGlobalStmt::Unit(u) => {
                u.primary || u.generics.iter().any(|p| p.specialization.is_some())
            }
            TempGlobalStmt::Func(f) => {
                f.symbol.primary || f.symbol.generics.iter().any(|p| p.specialization.is_some())
            }
            _ => false,
        })
    {
        s.edit_symbols().set_specializations(table);
        return;
    }
    let local = module
        .iter()
        .filter_map(|(stmt, _)| match stmt {
            TempGlobalStmt::Enum(e) => Some((
                c.symbol_name(&e.name),
                e.variants.iter().map(|v| v.0.clone()).collect(),
            )),
            _ => None,
        })
        .collect::<HashMap<_, Vec<String>>>();
    for (stmt, span) in module.iter() {
        let (name, params, visibility, func) = match stmt {
            TempGlobalStmt::Unit(u) if u.primary => {
                if !u.macro_units.is_empty() {
                    invalid(c, "A primary Unit cannot include members", *span);
                    return;
                }
                (&u.name, &u.generics, u.visibility, None)
            }
            TempGlobalStmt::Func(f) if f.symbol.primary => {
                let f = &f.symbol;
                (&f.name, &f.generics, f.visibility, Some(f))
            }
            TempGlobalStmt::Interface(f)
                if f.symbol.generics.iter().any(|p| p.specialization.is_some()) =>
            {
                invalid(c, "Interfaces cannot be specialized independently", *span);
                return;
            }
            _ => continue,
        };
        let n = params.iter().take_while(|p| p.const_type.is_none()).count();
        if n == params.len() || params.iter().any(|p| p.specialization.is_some()) {
            invalid(
                c,
                "A primary template requires at least one enum const parameter",
                *span,
            );
            return;
        }
        let mut enums = Vec::new();
        for p in &params[n..] {
            let Some(e) = p.const_type.as_ref().and_then(|(ty, _)| match ty {
                TempType::Path(path) => enum_name(c, &s, path, &local, None),
                _ => None,
            }) else {
                invalid(
                    c,
                    "Only enum const parameters may be specialized",
                    p.name_span,
                );
                return;
            };
            enums.push(e);
        }
        let primary = Primary {
            name: name.clone(),
            full: c.symbol_name(name),
            exported: visibility == TempVisibility::Export,
            bounds: bounds(c, &s, &params[..n]),
            enums,
            signature: func.map(|f| signature(c, &s, f)),
        };
        table.templates.insert(name.clone(), primary.clone());
        primaries.push(primary);
    }
    let ordinary_units = module
        .iter()
        .filter_map(|(item, _)| match item {
            TempGlobalStmt::Unit(u)
                if !u.primary && !u.generics.iter().any(|p| p.specialization.is_some()) =>
            {
                Some(u.name.clone())
            }
            _ => None,
        })
        .collect::<HashSet<_>>();
    let find = |name: &str| {
        let exact = canonical(c, &s, name);
        primaries.iter().find(|p| p.full == exact).or_else(|| {
            let mut candidates = primaries.iter().filter(|p| p.name == name);
            let first = candidates.next()?;
            candidates.next().is_none().then_some(first)
        })
    };

    for (stmt, span) in module.iter_mut() {
        let (name, params, vis, sign) = match stmt {
            TempGlobalStmt::Unit(u) if u.generics.iter().any(|p| p.specialization.is_some()) => {
                if u.is_union || u.resource.is_some() {
                    invalid(
                        c,
                        "Only Unit and function declarations can specialize a template",
                        *span,
                    );
                    return;
                }
                (&mut u.name, &mut u.generics, u.visibility, None)
            }
            TempGlobalStmt::Func(f)
                if f.symbol.generics.iter().any(|p| p.specialization.is_some()) =>
            {
                let sign = signature(c, &s, &f.symbol);
                (
                    &mut f.symbol.name,
                    &mut f.symbol.generics,
                    f.symbol.visibility,
                    Some(sign),
                )
            }
            _ => continue,
        };
        let Some(template) = find(name) else {
            invalid(
                c,
                "Specialization requires a unique visible primary template",
                *span,
            );
            return;
        };
        let n = template.bounds.len();
        if params.len() != n + template.enums.len()
            || params[..n]
                .iter()
                .any(|p| p.specialization.is_some() || p.const_type.is_some())
            || params[n..].iter().any(|p| p.specialization.is_none())
        {
            invalid(
                c,
                "Supply every enum variant and retain every type parameter",
                *span,
            );
            return;
        }
        if template.signature != sign || template.bounds != bounds(c, &s, &params[..n]) {
            invalid(
                c,
                "Specialization signature, bounds and lifetime contract must match the primary template",
                *span,
            );
            return;
        }
        let mut variants = vec![];
        for (p, e) in params[n..].iter().zip(&template.enums) {
            let Some(v) = variant(c, &s, p.specialization.as_ref().unwrap(), &local, e) else {
                invalid(c, &format!("Expected a variant of {e}"), p.name_span);
                return;
            };
            variants.push(v);
        }
        let key = Key {
            primary: template.full.clone(),
            variants,
        };
        params.truncate(n);
        *name = format!("{}$specialized${}", name, key.variants.join("$"));
        let full = c.symbol_name(name);
        let exported = vis == TempVisibility::Export;
        if exported && sign.is_none() {
            exports.insert(full.clone());
        }
        if table
            .visible
            .insert(
                key,
                Implementation {
                    file: id,
                    name: name.clone(),
                    full,
                    exported,
                },
            )
            .is_some()
        {
            invalid(
                c,
                "Conflicting visible specializations for the same enum variants",
                *span,
            );
            return;
        }
    }
    for (stmt, span) in module.iter_mut() {
        let TempGlobalStmt::Interface(f) = stmt else {
            continue;
        };
        let Some((owner, _)) = &mut f.symbol.owner else {
            continue;
        };
        let name = owner.segments.join("::");
        if ordinary_units.contains(&name) {
            continue;
        }
        let Some(p) = find(&name) else { continue };
        if p.signature.is_some() {
            continue;
        }
        let n = p.bounds.len();
        let args = &mut f.symbol.owner_args;
        let selected = if args.len() == n + p.enums.len() {
            args[n..]
                .iter()
                .zip(&p.enums)
                .map(|((t, _), e)| match t {
                    TempType::Path(path) => variant(c, &s, path, &local, e),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()
                .and_then(|variants| {
                    table.visible.get(&Key {
                        primary: p.full.clone(),
                        variants,
                    })
                })
        } else {
            None
        };
        let Some(imp) = selected.filter(|v| v.file == id) else {
            invalid(
                c,
                "Interfaces must belong to a Unit specialization in the same module, never to the primary template",
                *span,
            );
            return;
        };
        owner.segments = vec![imp.name.clone()];
        args.truncate(n);
    }
    s.edit_symbols().set_specializations(table);
}

// Local enums are evaluated after signatures. Canonicalize local keys once
// before freezing the declaration table and publishing it to importers.
pub(crate) fn finish(c: &mut Config, s: &mut dyn Resolution) {
    if s.current_symbols().specializations().templates.is_empty() {
        return;
    }
    let mut table = s.edit_symbols().take_specializations();
    for (mut key, imp) in std::mem::take(&mut table.visible) {
        if let Some(p) = table.templates.values().find(|p| p.full == key.primary) {
            for (name, variant) in p.enums.iter().zip(&mut key.variants) {
                if let Some(id) = s.local_type(name)
                    && let CompileType::Enum(e) = s.get_type(id).unqualified(s)
                    && let Some(index) = e.variants.iter().position(|n| n == variant)
                {
                    *variant = canonical_variant(e, index).to_owned();
                }
            }
        }
        let at = s
            .current_symbols()
            .declaration_span(&imp.full)
            .unwrap_or_else(|| (0..0).into());
        if table.visible.insert(key, imp).is_some() {
            invalid(
                c,
                "Conflicting visible specializations for the same enum value",
                at,
            );
            return;
        }
    }
    s.edit_symbols().set_specializations(table);
}

pub(crate) fn select(
    c: &mut Config,
    s: &dyn SymbolLookup,
    file: FileId,
    name: &str,
    args: &mut Vec<Spanned<TempType>>,
    span: Span,
) -> Result<Option<Implementation>, ()> {
    let Some(primary) = s.symbols_in(file).specializations().templates.get(name) else {
        return Ok(None);
    };
    let n = primary.bounds.len();
    if args.len() != n + primary.enums.len() {
        invalid(
            c,
            "A primary template requires all type arguments and enum variants",
            span,
        );
        return Err(());
    }
    let mut variants = Vec::new();
    for ((t, at), expected) in args[n..].iter().zip(&primary.enums) {
        let p = match t {
            TempType::Path(p) => Some(p),
            TempType::ConstArgument(e) => match e.as_ref() {
                TempExpr::Path(p) => Some(p),
                _ => None,
            },
            _ => None,
        };
        let Some(v) = p.and_then(|p| variant(c, s, p, &HashMap::new(), expected)) else {
            invalid(c, &format!("Expected a variant of {expected}"), *at);
            return Err(());
        };
        variants.push(v);
    }
    let key = Key {
        primary: primary.full.clone(),
        variants,
    };
    let scope = s
        .lexical_symbols()
        .map(|(t, _)| t)
        .unwrap_or(s.current_symbols());
    let Some(imp) = scope.specializations().visible.get(&key) else {
        invalid(
            c,
            &format!(
                "No visible specialization of {} for {}. Import the implementing module",
                primary.full,
                key.variants.join(", ")
            ),
            span,
        );
        return Err(());
    };
    args.truncate(n);
    Ok(Some(imp.clone()))
}

use crate::ast::symbols::SymbolStorage;
