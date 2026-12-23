//! Select alias dependencies independently of the complete table kept on disk.
use super::Symbols;
use mlc_semantic::ast::symbols::UsingTable;
use mlc_syntax::parser::out::*;
use mlc_syntax::parser::visit::{Visit, Visitor};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
struct References {
    names: Vec<String>,
    parameters: Vec<String>,
}
impl Visitor for References {
    fn path(&mut self, path: &TempPath) {
        if let Some(name) = path.segments.first()
            && !self.parameters.contains(name)
        {
            self.names.push(name.clone());
        }
    }
    fn enter_generics(&mut self, params: &[TempGenericParam]) {
        self.parameters
            .extend(params.iter().map(|p| p.name.clone()));
    }
    fn leave_generics(&mut self, params: &[TempGenericParam]) {
        self.parameters
            .truncate(self.parameters.len() - params.len());
    }
}

fn signatures(symbols: &Symbols, v: &mut impl Visitor) {
    symbols.functions.visit(v);
    symbols.interfaces.visit(v);
    symbols.enums.visit(v);
    symbols.units.visit(v);
    symbols.generics.visit(v);
}

pub(super) fn has_external_path(symbols: &Symbols) -> bool {
    #[derive(Default)]
    struct External(bool);
    impl Visitor for External {
        fn path(&mut self, path: &TempPath) {
            self.0 |= path.segments.len() > 1;
        }
    }
    let mut visitor = External::default();
    signatures(symbols, &mut visitor);
    symbols.inner.visit(&mut visitor);
    visitor.0
}
#[derive(Default)]
pub(super) struct PublicUsings {
    pub table: UsingTable,
    pub local_targets: HashSet<String>,
}

fn short_names(table: &UsingTable) -> UsingTable {
    table
        .iter()
        .map(|(name, target)| (name.rsplit("::").next().unwrap().to_owned(), target.clone()))
        .collect()
}

pub(super) fn public_table(symbols: &Symbols) -> PublicUsings {
    let all = short_names(&symbols.summary.using_table);
    if all.is_empty() {
        return PublicUsings::default();
    }
    let mut pending = References::default();
    signatures(symbols, &mut pending);
    let mut private = HashMap::new();
    for (item, _) in &symbols.inner {
        match item {
            TempGlobalStmt::Using(alias) if alias.visibility == TempVisibility::Export => {
                pending.names.push(alias.name.clone());
            }
            TempGlobalStmt::Variable(v) if v.exported => v.ty.visit(&mut pending),
            TempGlobalStmt::Unit(v) => {
                private.insert(v.name.as_str(), item);
            }
            TempGlobalStmt::Enum(v) => {
                private.insert(v.name.as_str(), item);
            }
            TempGlobalStmt::Generic(v) => {
                private.insert(v.name.as_str(), item);
            }
            TempGlobalStmt::Func(v) => {
                private.insert(v.symbol.name.as_str(), item);
            }
            TempGlobalStmt::MacroFunc(v) if v.visibility == TempVisibility::Export => {
                v.visit(&mut pending)
            }
            TempGlobalStmt::MacroUnit(v) if v.visibility == TempVisibility::Export => {
                v.visit(&mut pending)
            }
            TempGlobalStmt::MacroBinding(_) => item.visit(&mut pending),
            TempGlobalStmt::Interface(v)
                if v.symbol
                    .attributes
                    .iter()
                    .any(|a| a.starts_with("operator(")) =>
            {
                v.visit(&mut pending)
            }
            _ => {}
        }
    }
    let owner = symbols
        .summary
        .using_table
        .keys()
        .next()
        .and_then(|key| key.rsplit_once("::"))
        .map(|(module, _)| module);
    let mut result = PublicUsings::default();
    let mut visited = HashSet::new();
    while let Some(name) = pending.names.pop() {
        if !visited.insert(name.clone()) {
            continue;
        }
        if let Some(target) = all.get(&name) {
            result.table.insert(name, target.clone());
            let local = match target.rsplit_once("::") {
                Some((module, short)) if Some(module) == owner => short,
                Some(_) => continue,
                None => target,
            };
            if private.contains_key(local) {
                result.local_targets.insert(local.to_owned());
                pending.names.push(local.to_owned());
            }
        } else if let Some(decl) = private.get(name.as_str()) {
            decl.visit(&mut pending);
        }
    }
    result
}

pub(super) fn template_hash(
    items: &[&Spanned<TempGlobalStmt>],
    table: &UsingTable,
) -> Result<String, String> {
    let mut aliases = short_names(table);
    let declarations = items
        .iter()
        .filter(|(item, _)| !matches!(item, TempGlobalStmt::Using(_)))
        .collect::<Vec<_>>();
    if aliases.is_empty() {
        return super::semantic_hash(&declarations);
    }
    let mut refs = References::default();
    for item in &declarations {
        item.visit(&mut refs);
    }
    let names: HashSet<_> = refs.names.into_iter().collect();
    aliases.retain(|name, _| names.contains(name));
    if aliases.is_empty() {
        return super::semantic_hash(&declarations);
    }
    super::semantic_hash(&(&declarations, aliases.into_iter().collect::<Vec<_>>()))
}
