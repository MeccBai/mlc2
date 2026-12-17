use super::{BuildPlan, TargetIndex, TargetInput};
use mlc_core::ast::symbols::UsingExpander;
use mlc_diagnostic::{Diagnostic, Report, error::IllegalUseError};
use mlc_syntax::parser::out::{TempGlobalStmt, TempVisibility};
use std::collections::HashMap;

impl BuildPlan {
    /// Publish only exported names, keeping the complete table on its owner.
    pub(super) fn expand_usings(&mut self) -> Result<(), Report> {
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
            for (item, _) in items {
                if let TempGlobalStmt::Using(alias) = item
                    && alias.visibility == TempVisibility::Export
                {
                    let name = format!("{owner}::{}", alias.name);
                    if let Some(terminal) = table.get(&name) {
                        exports.insert(name, (id, terminal.clone()));
                    }
                }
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
