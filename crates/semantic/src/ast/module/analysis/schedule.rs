use super::{AbstractSyntaxTree, Job, PackageSymbolTable};

// Charge even empty bodies for setup, and stop scanning once the batch qualifies.
fn enough_work(jobs: &[(usize, Job)]) -> bool {
    const MIN_BODY_BYTES: usize = 384;
    const PARALLEL_BYTES: usize = 6 * 1024;
    let mut work = 0;
    for (_, job) in jobs {
        let (Job::Function(_, scope) | Job::Interface(_, scope)) = job;
        let mut bytes = 0;
        for (_, span) in &scope.statements {
            bytes += span.end - span.start;
            if work + bytes >= PARALLEL_BYTES {
                return true;
            }
        }
        work += bytes.max(MIN_BODY_BYTES);
        if work >= PARALLEL_BYTES {
            return true;
        }
    }
    false
}

/// One instance-claim round covers all ready bodies, including tiny modules.
/// Keep the jobs available until commit in case a cross-worker cycle needs replay.
pub(super) fn run(
    jobs: Vec<(usize, Job)>,
    owners: &mut [&mut AbstractSyntaxTree],
    package: &mut PackageSymbolTable,
    mut publish: Option<&mut (dyn FnMut(&mut PackageSymbolTable) + Send)>,
) {
    let results = if enough_work(&jobs) {
        let executor = crate::constant_eval::executor();
        mlc_instance::parallel_with(
            &jobs,
            package,
            || crate::constant_eval::install_optional(executor.clone()),
            |(owner, job), view| {
                let mut local = owners[*owner].config.worker();
                let body = job.clone().analyze(&mut local, view);
                (*owner, local, body)
            },
            publish
                .as_mut()
                .map(|f| &mut **f as &mut (dyn FnMut(&mut PackageSymbolTable) + Send)),
        )
    } else {
        None
    };
    let commit = |ast: &mut AbstractSyntaxTree, local, body| {
        ast.config.merge_worker(local);
        ast.body.push(body);
    };
    if let Some(results) = results {
        for (owner, local, body) in results {
            commit(owners[owner], local, body);
        }
    } else {
        if let Some(publish) = publish {
            publish(package);
        }
        for (owner, job) in jobs {
            let ast = &mut owners[owner];
            let mut local = ast.config.worker();
            let body = job.analyze(&mut local, package);
            commit(ast, local, body);
        }
    }
}
