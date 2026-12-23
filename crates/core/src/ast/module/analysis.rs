use super::*;
use crate::ast::function::{FuncBody, Interface};
use crate::ast::symbols::Resolution;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Clone)]
enum Job {
    Function(arena::FuncIndex, parser::out::TempScope),
    Interface(arena::InterfaceIndex, parser::out::TempScope),
}
impl Job {
    fn analyze(self, config: &mut Config, package: &mut PackageSymbolTable) -> Function {
        let mut symbols = package.resolve_context(config.file_id());
        let attributes = match &self {
            Self::Function(id, _) => &symbols.get_function_regular(*id).attributes,
            Self::Interface(id, _) => &symbols.get_interface_regular(*id).attributes,
        };
        let suppressed = attributes.contains(&crate::ast::attribute::FuncAttribute::NoWarning);
        config.with_warning_scope(suppressed, |config| match self {
            Self::Function(id, scope) => {
                Function::Func(FuncBody::new(config, id, Some(scope), &mut symbols))
            }
            Self::Interface(id, scope) => {
                Function::Interface(Interface::new(config, id, Some(scope), &mut symbols))
            }
        })
    }
}

pub(super) fn parse(
    config: &mut Config,
    package: &mut PackageSymbolTable,
    mut pending: PendingBodies,
) -> Vec<Function> {
    let mut symbols = package.resolve_context(config.file_id());
    global_initializer::declare(config, &mut symbols, std::mem::take(&mut pending.globals));
    if config.is_poisoned() {
        return Vec::new();
    }
    crate::ast::gir::verify::definitions(config, &mut symbols, &pending);
    if config.is_poisoned() {
        return Vec::new();
    }
    let jobs: Vec<_> = pending
        .functions
        .into_iter()
        .filter_map(|(id, scope)| match id {
            EnumBool::True(id) => Some(Job::Function(id, scope?)),
            _ => None,
        })
        .chain(
            pending
                .interfaces
                .into_iter()
                .filter_map(|(id, scope)| match id {
                    EnumBool::True(id) => Some(Job::Interface(id, scope?)),
                    _ => None,
                }),
        )
        .collect();
    let mut body = parallel(&jobs, config, package).unwrap_or_else(|| {
        let mut bodies = Vec::new();
        for job in jobs {
            if config.is_poisoned() {
                break;
            }
            bodies.push(job.analyze(config, package));
        }
        bodies
    });
    let mut symbols = package.resolve_context(config.file_id());
    let mut functions = symbols
        .local()
        .instances
        .functions
        .values()
        .cloned()
        .collect::<Vec<_>>();
    functions.sort_by_key(|body| symbols.get_function_regular(body.symbol).name.clone());
    body.extend(functions.into_iter().map(Function::Func));
    let mut interfaces = symbols
        .local()
        .instances
        .interfaces
        .values()
        .cloned()
        .collect::<Vec<_>>();
    interfaces.sort_by_key(|body| symbols.get_interface_regular(body.symbol).name.clone());
    body.extend(interfaces.into_iter().map(Function::Interface));

    if !config.is_poisoned() {
        crate::ast::eligibility::check(config, &mut symbols, &body);
    }
    body
}

// A worker holding an Active lease must not steal a task which can wait
// for that lease. A nested host compilation continues on this same worker.
thread_local! { static RESOLVING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
struct Resolving;
impl Drop for Resolving {
    fn drop(&mut self) {
        RESOLVING.set(false);
    }
}
fn parallel(
    jobs: &[Job],
    config: &mut Config,
    package: &mut PackageSymbolTable,
) -> Option<Vec<Function>> {
    use rayon::prelude::*;
    if jobs.len() < 2 || RESOLVING.get() {
        return None;
    }
    let workers = rayon::current_num_threads().min(jobs.len());
    if workers < 2 {
        return None;
    }
    let mut batch = package.worker_batch();
    let cursor = AtomicUsize::new(0);
    let executor = crate::constant_eval::executor();
    let results: Vec<_> = (0..workers)
        .into_par_iter()
        .filter_map(|_| {
            let first = cursor.fetch_add(1, Ordering::Relaxed);
            if first >= jobs.len() {
                return None;
            }
            RESOLVING.set(true);
            let _resolving = Resolving;
            let _guard = crate::constant_eval::install_optional(executor.clone());
            let mut view = batch.worker_view();
            let mut output = Vec::new();
            let mut i = first;
            while let Some(job) = jobs.get(i) {
                let mut local = config.worker();
                let f = job.clone().analyze(&mut local, &mut view);
                output.push((i, local, f));
                i = cursor.fetch_add(1, Ordering::Relaxed);
            }
            Some((view, output))
        })
        .collect();
    let mut ordered = Vec::with_capacity(jobs.len());
    for (view, output) in results {
        batch.join_worker(view);
        ordered.extend(output);
    }
    if !package.commit_workers(batch) {
        return None;
    }
    ordered.sort_unstable_by_key(|(i, _, _)| *i);
    Some(
        ordered
            .into_iter()
            .map(|(_, local, body)| {
                config.merge_worker(local);
                body
            })
            .collect(),
    )
}
