use super::{Config, Function, Job, PackageSymbolTable};
pub(super) fn parallel(
    jobs: &[Job],
    config: &mut Config,
    package: &mut PackageSymbolTable,
) -> Option<Vec<Function>> {
    let executor = crate::constant_eval::executor();
    let results = mlc_instance::parallel(
        jobs,
        package,
        || crate::constant_eval::install_optional(executor.clone()),
        |job, view| {
            let mut local = config.worker();
            let body = job.clone().analyze(&mut local, view);
            (local, body)
        },
    )?;
    Some(
        results
            .into_iter()
            .map(|(local, body)| {
                config.merge_worker(local);
                body
            })
            .collect(),
    )
}
