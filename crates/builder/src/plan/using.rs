use super::{BuildPlan, TargetIndex, TargetInput};
use mlc_semantic::ast::symbols::{UsingExpander, UsingTable};
use mlc_diagnostic::{Diagnostic, Report, error::IllegalUseError};
use mlc_syntax::parser::out::{TempGlobalStmt, TempVisibility};
use std::collections::HashMap;

fn exported_aliases<'a>(
    items: &'a mlc_syntax::parser::out::TempModule,
    owner: &'a str,
    table: &'a UsingTable,
) -> impl Iterator<Item = (String, String)> + 'a {
    items.iter().filter_map(move |(item, _)| {
        let TempGlobalStmt::Using(alias) = item else {
            return None;
        };
        if alias.visibility != TempVisibility::Export {
            return None;
        }
        let name = format!("{owner}::{}", alias.name);
        let value = table.get(&name)?;
        Some((name, value.clone()))
    })
}

impl BuildPlan {
    /// Include direct uses of qualified aliases even if there is no local using.
    pub fn visible_usings(&self, id: TargetIndex) -> UsingTable {
        let mut visible = self.targets[id.0].usings.clone();
        for dep in self.visible_imports(id) {
            let t = &self.targets[dep.0];
            let items = match &t.input {
                TargetInput::Source { module, .. } => module,
                TargetInput::Declaration(a) => &a.manifest.symbols.inner,
                TargetInput::Builtin(_) => continue,
            };
            visible.extend(exported_aliases(items, &t.module_name, &t.usings));
        }
        visible
    }
    /// Publish only exported names, keeping the complete table on its owner.
    pub fn expand_usings(&mut self) -> Result<(), Report> {
        let mut exports: HashMap<String, (TargetIndex, String)> = HashMap::new();
        for &id in &self.order {
            let target = &self.targets[id.0];
            let owner = &target.module_name;
            let (items, table) = match &target.input {
                TargetInput::Source { module, text, .. } => {
                    let visible = std::cell::LazyCell::new(|| self.visible_imports(id));
                    let table =
                        UsingExpander::module(owner, module.iter().map(|(item, _)| item), |name| {
                            let (origin, terminal) = exports.get(name)?;
                            visible.contains(origin).then(|| terminal.clone())
                        })
                        .map_err(|name| {
                            let short = name.rsplit("::").next().unwrap();
                            let span = module
                                .iter()
                                .find_map(|(item, _)| match item {
                                    TempGlobalStmt::Using(alias) if alias.name == short => {
                                        Some(alias.name_span.into_range())
                                    }
                                    _ => None,
                                })
                                .expect("cycle belongs to a local alias");
                            Report::new(vec![
                                Diagnostic::error(format!(
                                    "{}: {name}",
                                    IllegalUseError::CyclicUsing
                                ))
                                .at(
                                    target.file.to_string_lossy(),
                                    text.as_str(),
                                    span,
                                ),
                            ])
                        })?;
                    (module, table)
                }
                TargetInput::Declaration(artifact) => {
                    let symbols = &artifact.manifest.symbols;
                    (&symbols.inner, symbols.summary.using_table.clone())
                }
                TargetInput::Builtin(_) => continue,
            };
            for (name, terminal) in exported_aliases(items, owner, &table) {
                exports.insert(name, (id, terminal));
            }
            self.targets[id.0].usings = table;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::plan::{BuildPlan, ImportResolver};
    use std::fs;

    #[test]
    fn tables_are_ready_before_macros_and_semantic_validation() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let entry = root.join("main.mml");
        fs::write(
            root.join("dep.mml"),
            "using Hidden = i32; export using Value = Hidden;",
        )
        .unwrap();
        fs::write(&entry, "import dep; using A = B; using B = dep::Value; using C = dep::Hidden; using D = Unknown;").unwrap();
        let resolver = ImportResolver { lib_dirs: vec![] };
        let plan = BuildPlan::discover(&entry, &resolver).unwrap();
        let target = &plan.targets[plan.entry.0];
        let visible = plan.visible_usings(plan.entry);
        assert_eq!(visible["dep::Value"], "i32");
        assert!(!visible.contains_key("dep::Hidden"));
        let table = &target.usings;
        assert_eq!(table["main::A"], "i32");
        assert_eq!(table["main::B"], "i32");
        assert_eq!(table["main::C"], "dep::Hidden");
        assert_eq!(table["main::D"], "main::Unknown");
        assert!(std::ptr::eq(
            plan.macro_context().targets[plan.entry.0].usings,
            table
        ));
        for source in ["using A = A;", "using A = B; using B = A;"] {
            fs::write(&entry, source).unwrap();
            let report = BuildPlan::discover(&entry, &resolver).unwrap_err();
            assert!(report.contains("Cyclic using aliases"));
            assert_eq!(report.diagnostics[0].source.as_ref().unwrap().span, 6..7);
        }
    }
}
