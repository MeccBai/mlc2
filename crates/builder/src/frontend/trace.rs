//! Recover call sites only for failed instances. ELIR contains calls from
//! every consumer, including workers which reused the winning signature.
use super::*;
use mlc_diagnostic::report::Source;
use mlc_semantic::ast::linear::LinearBody;
use mlc_syntax::parser::out::Span;
use std::collections::VecDeque;

struct Site {
    caller: Option<Callable>,
    file: FileId,
    span: Span,
}

pub(super) struct Calls<'a> {
    plan: &'a BuildPlan,
    incoming: HashMap<Callable, Vec<Site>>,
}

impl<'a> Calls<'a> {
    pub(super) fn collect(
        bodies: &[Body<'_>],
        package: &PackageSymbolTable,
        instances: &HashSet<Callable>,
        plan: &'a BuildPlan,
    ) -> Self {
        let mut incoming: HashMap<Callable, Vec<Site>> = HashMap::new();
        let mut record = |file, caller, body: &LinearBody| {
            for call in body.calls() {
                if let Some(target) = Callable::from_call(call.callee)
                    && instances.contains(&target)
                {
                    incoming.entry(target).or_default().push(Site {
                        caller,
                        file,
                        span: call.span,
                    });
                }
            }
        };
        for &body in bodies {
            match body {
                Body::Function(f) => {
                    let node = Callable::of(f);
                    if let Ok(body) = f.elir() {
                        record(node.file(), instances.contains(&node).then_some(node), body);
                    }
                }
                Body::Globals(file) => {
                    if let Some(table) = package.file(file)
                        && let Ok(globals) = &table.global_initializers
                    {
                        record(file, None, &globals.body);
                    }
                }
            }
        }
        Self { plan, incoming }
    }

    fn key(&self, site: &Site) -> (&std::path::Path, usize, usize) {
        (
            &self.plan.targets[site.file.target_index()].file,
            site.span.start,
            site.span.end,
        )
    }

    fn source(
        &self,
        site: &Site,
        files: &mut HashMap<FileId, std::sync::Arc<str>>,
    ) -> Option<Source> {
        let (path, start, end) = self.key(site);
        let text = match files.entry(site.file) {
            std::collections::hash_map::Entry::Occupied(e) => e.get().clone(),
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(std::fs::read_to_string(path).ok()?.into()).clone()
            }
        };
        text.get(start..end)?;
        Some(Source {
            file: path.to_string_lossy().into_owned(),
            text,
            span: start..end,
        })
    }

    pub(super) fn annotate(&self, failed: Callable, report: &mut Report) {
        // Walk towards callers, stopping at ordinary functions. Each instance
        // is visited once, even for recursion or a diamond of specializations.
        let mut queue = VecDeque::from([(failed, 0usize)]);
        let mut seen = HashSet::from([failed]);
        let mut roots = Vec::new();
        let mut steps = Vec::new();
        while let Some((node, depth)) = queue.pop_front() {
            for site in self.incoming.get(&node).into_iter().flatten() {
                if let Some(parent) = site.caller {
                    if seen.insert(parent) {
                        queue.push_back((parent, depth + 1));
                    }
                    if parent != node {
                        steps.push((std::cmp::Reverse(depth), site));
                    }
                } else {
                    roots.push(site);
                }
            }
        }
        roots.sort_by_key(|s| self.key(s));
        roots.dedup_by_key(|s| self.key(s));
        steps.sort_by_key(|(depth, s)| (*depth, self.key(s)));
        let mut visited = HashSet::new();
        steps.retain(|(_, s)| visited.insert(self.key(s)));
        let mut files = HashMap::new();
        let mut calls = roots
            .into_iter()
            .filter_map(|site| self.source(site, &mut files));
        let Some(primary) = calls.next() else { return };
        let mut notes: Vec<_> = calls
            .map(|s| ("same instance also requested here".to_owned(), s))
            .collect();
        notes.extend(
            steps
                .into_iter()
                .filter_map(|(_, s)| self.source(s, &mut files))
                .map(|s| ("instantiated here".to_owned(), s)),
        );
        for diagnostic in &mut report.diagnostics {
            if let Some(origin) = diagnostic.source.replace(primary.clone()) {
                diagnostic.related.extend(notes.iter().cloned());
                diagnostic
                    .related
                    .push(("error in instantiated code".into(), origin));
            }
        }
    }
}
