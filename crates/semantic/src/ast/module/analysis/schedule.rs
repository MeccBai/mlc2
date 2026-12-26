use super::{AbstractSyntaxTree, Job, PackageSymbolTable};

/// One instance-claim round covers all ready bodies, including tiny modules.
/// Keep the jobs available until commit in case a cross-worker cycle needs replay.
pub(super) fn run(
    jobs: Vec<(usize, Job)>,
    owners: &mut [&mut AbstractSyntaxTree],
    package: &mut PackageSymbolTable,
    mut publish: Option<&mut (dyn FnMut(&mut PackageSymbolTable) + Send)>,
) {
    let executor = crate::constant_eval::executor();
    let results = mlc_instance::parallel_with(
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
    );
    if let Some(results) = results {
        for (owner, local, body) in results {
            let ast = &mut owners[owner];
            ast.config.merge_worker(local);
            ast.body.push(body);
        }
    } else {
        if let Some(publish) = publish {
            publish(package);
        }
        for (owner, job) in jobs {
            let ast = &mut owners[owner];
            if !ast.config.is_poisoned() {
                ast.body.push(job.analyze(&mut ast.config, package));
            }
        }
    }
}
