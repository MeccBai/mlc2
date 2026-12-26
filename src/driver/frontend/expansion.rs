//! Compilation-only expansion cache. Editor requests always build the call index.
use mlc_builder::{
    artifacts::{cache, content_hash, to_binary},
    plan::{BuildPlan, TargetInput},
};
use mlc_macros::{ExpandedBody, ExpansionCache};
use mlc_syntax::parser::out::*;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

/// Only elide expansion when the entire program is free of definitions,
/// metadata and calls which can change the syntax seen by semantic analysis.
pub(super) fn inert(plan: &BuildPlan) -> bool {
    plan.targets.iter().all(|t| {
        let TargetInput::Source { module, .. } = &t.input else {
            return false;
        };
        mlc_macros::inert(module)
    })
}

pub(super) fn expand(
    plan: &BuildPlan,
    modules: &mut HashMap<usize, TempModule>,
    root: Option<&Path>,
    dirty: &[bool],
) -> Result<(), String> {
    let context = plan.macro_context();
    let Some(root) = root else {
        return mlc_macros::expand(&context, modules);
    };
    // Resolve definitions from the current graph even on a cache hit. Helpers
    // may be injected into a provider by callers that did not exist last time.
    let Some(entries) = Entries::new(plan, modules, root, dirty) else {
        return mlc_macros::expand(&context, modules);
    };
    mlc_macros::expand_cached(&context, modules, &entries)
}

struct Entries<'a> {
    paths: Vec<PathBuf>,
    dirty: &'a [bool],
}
impl<'a> Entries<'a> {
    fn new(
        plan: &BuildPlan,
        modules: &HashMap<usize, TempModule>,
        root: &Path,
        dirty: &'a [bool],
    ) -> Option<Self> {
        // The expander observes all macro definitions, aliases, reflected
        // types and callable signatures. It never inspects another ordinary
        // function's body. Keep this environment independent of those edits.
        let mut environment = Vec::new();
        let mut inputs = Vec::new();
        for target in &plan.targets {
            let id = target.id.0;
            let module = &modules[&id];
            let mut declarations = Vec::new();
            let mut functions = Vec::new();
            let mut methods = Vec::new();
            for (item, _) in module {
                match item {
                    TempGlobalStmt::Func(f) => functions.push(&f.symbol),
                    TempGlobalStmt::Interface(f) => methods.push(&f.symbol),
                    _ => declarations.push(item),
                }
            }
            environment.push((
                &target.file,
                &target.module_name,
                &target.usings,
                target.requires.iter().map(|id| id.0).collect::<Vec<_>>(),
                target.reexports.iter().map(|id| id.0).collect::<Vec<_>>(),
                matches!(target.input, TargetInput::Builtin(_)),
                declarations,
                functions,
                methods,
            ));
            inputs.push(content_hash(&to_binary(module).ok()?));
        }
        let shared = content_hash(
            &to_binary(&(super::super::SEMANTIC_REVISION, &plan.triplet, environment)).ok()?,
        );
        let base = root.join(".expansion");
        let paths = inputs
            .into_iter()
            .enumerate()
            .map(|(id, input)| base.join(content_hash(format!("{shared}-{id}-{input}").as_bytes())))
            .collect();
        Some(Self { paths, dirty })
    }
}

type Record = (
    usize,
    Vec<(String, usize)>,
    TempModule,
    Vec<(usize, TempGlobalStmt)>,
    usize,
    Vec<(String, usize)>,
);
impl ExpansionCache for Entries<'_> {
    fn lookup(&self, id: usize, serial: usize, shapes: &[(String, usize)]) -> Option<ExpandedBody> {
        if self.dirty[id] {
            return None;
        }
        let (start, previous, module, helpers, next_serial, shapes_out): Record =
            cache::read(&self.paths[id]).ok()??;
        if start != serial
            || previous != shapes
            || next_serial < serial
            || helpers.iter().any(|(owner, _)| *owner >= self.paths.len())
        {
            return None;
        }
        Some(ExpandedBody {
            module,
            helpers,
            next_serial,
            shapes: shapes_out,
        })
    }
    fn save(
        &self,
        id: usize,
        serial: usize,
        module: &TempModule,
        helpers: &[(usize, TempGlobalStmt)],
        next_serial: usize,
        shapes: &[(String, usize)],
        first_shape: usize,
    ) {
        let (previous, added) = shapes.split_at(first_shape);
        let _ = cache::write(
            &self.paths[id],
            &(serial, previous, module, helpers, next_serial, added),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mlc_builder::{frontend::Pipeline, plan::ImportResolver};
    use std::fs;

    fn plan(root: &Path) -> BuildPlan {
        BuildPlan::discover(&root.join("main.mml"), &ImportResolver { lib_dirs: vec![] }).unwrap()
    }

    #[test]
    fn plain_functions_allow_elision_but_macro_and_metadata_calls_do_not() {
        let tmp = tempfile::tempdir().unwrap();
        let entry = tmp.path().join("main.mml");
        for (body, expected) in [
            ("var n:i64=2; n=(n*3+4)%7; return cast<i32>(n);", true),
            ("if true { return missing!(); } return 0;", false),
            ("return std::meta::insert<i32>(1);", false),
        ] {
            fs::write(&entry, format!("func main()->i32 {{ {body} }}")).unwrap();
            assert_eq!(inert(&plan(tmp.path())), expected, "{body}");
        }
    }

    #[test]
    fn cached_callers_replay_helpers_and_recheck_numbering_and_definitions() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::write(
            root.join("main.mml"),
            "import first; import second; func main() {}",
        )
        .unwrap();
        let provider = root.join("provider.mml");
        let first = root.join("first.mml");
        let caller = "import provider; export func f()->i32 { return provider::answer!(); }";
        fs::write(
            &provider,
            "import std::meta; export macro func answer!()->i32 { return 42; }",
        )
        .unwrap();
        fs::write(&first, caller).unwrap();
        fs::write(root.join("second.mml"), caller).unwrap();
        let check = |hit: bool| {
            let plan = plan(root);
            let mut parsed =
                Pipeline::load(&plan, mlc_manifest::Target::default().triplet()).unwrap();
            let dirty = vec![false; plan.targets.len()];
            let entries = Entries::new(&plan, &parsed, root, &dirty).unwrap();
            let second = plan
                .targets
                .iter()
                .find(|t| t.module_name == "second")
                .unwrap()
                .id
                .0;
            assert_eq!(entries.lookup(second, 1, &[]).is_some(), hit);
            let mut expected = parsed.clone();
            mlc_macros::expand(&plan.macro_context(), &mut expected).unwrap();
            expand(&plan, &mut parsed, Some(root), &dirty).unwrap();
            assert_eq!(parsed, expected);
            entries.paths[second].clone()
        };
        check(false);
        let file = check(true);
        fs::write(file, b"invalid").unwrap();
        check(false);
        fs::write(
            &first,
            "import provider; export func f()->i32 { return 0; }",
        )
        .unwrap();
        check(true); // same second input, but actual starting serial is now zero
        fs::write(&first, caller).unwrap();
        fs::write(
            &provider,
            "import std::meta; export macro func answer!()->i32 { return 43; }",
        )
        .unwrap();
        check(false);
    }
}
