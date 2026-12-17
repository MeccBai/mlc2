use crate::ast::symbol_name::SymbolName;
use crate::ast::types::{BaseType, CompileType};
use crate::parser::out::{TempGlobalStmt, TempType};
use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;

/// Portable names only. Each entry points to the terminal declaration.
pub type UsingTable = BTreeMap<String, String>;

pub struct UsingExpander<'a> {
    declarations: &'a UsingTable,
    resolved: UsingTable,
}

impl<'a> UsingExpander<'a> {
    /// Resolve syntax paths before declaration collection. Existence and kind
    /// are checked later, when the semantic namespace is available.
    pub fn module<'m>(
        owner: &str,
        items: impl Iterator<Item = &'m TempGlobalStmt>,
        upstream: impl Fn(&str) -> Option<String>,
    ) -> Result<UsingTable, String> {
        static PRIMITIVES: LazyLock<HashSet<String>> = LazyLock::new(|| {
            BaseType::base_types()
                .into_iter()
                .filter_map(|(_, ty)| match ty {
                    CompileType::Base(base) => Some(base.name()),
                    _ => None,
                })
                .chain([String::from("str")])
                .collect()
        });
        let direct = items
            .filter_map(|item| {
                let TempGlobalStmt::Using(alias) = item else {
                    return None;
                };
                let TempType::Path(path) = &alias.target.0 else {
                    return None;
                };
                let mut target = SymbolName::path(&path.segments);
                if path.segments.len() == 1 && !PRIMITIVES.contains(&target) {
                    target = SymbolName::member(owner, &target);
                }
                Some((SymbolName::member(owner, &alias.name), target))
            })
            .collect();
        UsingExpander::new(&direct).expand(upstream)
    }

    fn new(declarations: &'a UsingTable) -> Self {
        Self {
            declarations,
            resolved: UsingTable::new(),
        }
    }

    /// Walk each local edge once. An upstream table already contains final names.
    /// An explicit work list also keeps long alias chains off the native stack.
    pub fn expand(
        mut self,
        upstream: impl Fn(&str) -> Option<String>,
    ) -> Result<UsingTable, String> {
        let mut active = HashSet::new();
        for start in self.declarations.keys() {
            if self.resolved.contains_key(start) {
                continue;
            }
            let mut current = start;
            let target = loop {
                if let Some(target) = self.resolved.get(current) {
                    break target.clone();
                }
                let Some(next) = self.declarations.get(current) else {
                    break upstream(current).unwrap_or_else(|| current.clone());
                };
                if !active.insert(current) {
                    return Err(current.clone());
                }
                current = next;
            };
            for name in active.drain() {
                self.resolved.insert(name.clone(), target.clone());
            }
        }
        Ok(self.resolved)
    }
}
