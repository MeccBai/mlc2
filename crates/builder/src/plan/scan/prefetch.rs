use super::*;
use rayon::ScopeFifo;
use std::sync::Mutex;

type Jobs = Mutex<HashMap<PathBuf, Option<Result<Loaded, mlc_diagnostic::Report>>>>;

impl Scanner<'_> {
    pub(super) fn prefetch(&mut self, roots: &[PathBuf]) {
        if mlc_instance::parallelism(2) == 1 {
            // No global pool for standalone callers, no nested work stealing
            // while a CTFE worker is holding an instance claim.
            let mut pending = std::collections::VecDeque::from_iter(
                roots.iter().map(|path| (path.clone(), true)),
            );
            while let Some((file, root)) = pending.pop_front() {
                if self.known.contains_key(&file) || self.loaded.contains_key(&file) {
                    continue;
                }
                let result = self.load(&file, root, |path| {
                    pending.push_back((path.to_owned(), false))
                });
                self.loaded.insert(file, Some(result));
            }
            return;
        }

        let jobs = Jobs::new(std::mem::take(&mut self.loaded));
        rayon::scope_fifo(|scope| {
            for file in roots {
                self.schedule(scope, &jobs, file, true);
            }
        });
        self.loaded = jobs.into_inner().unwrap();
    }

    fn schedule<'s>(&'s self, scope: &ScopeFifo<'s>, jobs: &'s Jobs, file: &Path, root: bool) {
        if self.known.contains_key(file) {
            return;
        }
        // Reserve before spawning. A diamond or a cycle never waits on a
        // parent; the ordered DFS reports errors after the scope drains.
        let file = {
            let mut jobs = jobs.lock().unwrap();
            if jobs.contains_key(file) {
                return;
            }
            jobs.insert(file.to_owned(), None);
            file.to_owned()
        };
        scope.spawn_fifo(move |scope| {
            let result = self.load(&file, root, |child| {
                self.schedule(scope, jobs, child, false)
            });
            *jobs.lock().unwrap().get_mut(&file).unwrap() = Some(result);
        });
    }
}
