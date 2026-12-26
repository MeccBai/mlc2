//! Group complete modules by directory, then promote undersized tails.
use std::{collections::BTreeMap, path::PathBuf};

pub(super) fn configured() -> Result<Option<usize>, String> {
    if !cfg!(feature = "bench-single-cgu") {
        return Ok(None);
    }
    std::env::var_os("MLC_CGU_KIB")
        .map(|raw| {
            raw.to_str()
                .and_then(|s| s.parse::<usize>().ok())
                .filter(|n| *n > 0)
                .and_then(|n| n.checked_mul(1024))
                .filter(|n| *n <= usize::MAX / 2)
                .ok_or_else(|| "MLC_CGU_KIB must be a positive KiB count".to_owned())
        })
        .transpose()
}

struct Group<T> {
    size: usize,
    modules: Vec<T>,
}

impl<T> Default for Group<T> {
    fn default() -> Self {
        Self {
            size: 0,
            modules: Vec::new(),
        }
    }
}

pub(super) const TARGET: usize = 500 * 1024;

pub(super) fn project(
    plan: &mlc_builder::plan::BuildPlan,
    modules: &[(usize, String)],
    previous: Option<&crate::driver::deps::Dependencies>,
) -> Vec<Vec<usize>> {
    let mut files = BTreeMap::new();
    for (id, ir) in modules {
        let t = &plan.targets[*id];
        if t.project_source && t.ctfe.is_none() && t.artifact_stems.len() <= 1 {
            files.insert(t.file.clone(), (*id, ir.len()));
        }
    }
    let mut groups = Vec::new();
    if let Some(snapshot) = previous {
        for paths in snapshot.groups().into_values() {
            let Some(items) = paths
                .iter()
                .map(|path| files.get(*path).copied())
                .collect::<Option<Vec<_>>>()
            else {
                continue;
            };
            let size: usize = items.iter().map(|(_, n)| n).sum();
            if size > TARGET + TARGET / 2 {
                continue;
            }
            for path in paths {
                files.remove(path);
            }
            groups.push(items.into_iter().map(|(id, _)| id).collect());
        }
    }
    groups.extend(
        pack(
            files.into_iter().map(|(path, (id, size))| (path, id, size)),
            TARGET,
        )
        .into_iter()
        .filter(|g| g.len() > 1),
    );
    for group in &mut groups {
        group.sort_by_key(|&id| &plan.targets[id].file);
    }
    groups
}

pub(super) fn partition(
    inputs: impl Iterator<Item = (PathBuf, String)>,
    target: usize,
) -> Vec<Vec<String>> {
    let groups = pack(
        inputs.map(|(path, ir)| {
            let size = ir.len();
            (path, ir, size)
        }),
        target,
    );
    let sizes = groups
        .iter()
        .map(|g| g.iter().map(String::len).sum::<usize>());
    if std::env::var_os("MLC_TIMINGS").as_deref() == Some("1".as_ref()) {
        eprintln!(
            "[cgu] count={} bytes={} min={} max={}",
            groups.len(),
            sizes.clone().sum::<usize>(),
            sizes.clone().min().unwrap_or(0),
            sizes.max().unwrap_or(0)
        );
    }
    groups
}

fn pack<T>(inputs: impl Iterator<Item = (PathBuf, T, usize)>, target: usize) -> Vec<Vec<T>> {
    let mut dirs = BTreeMap::<PathBuf, Vec<Group<T>>>::new();
    let mut files: Vec<_> = inputs.collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    for (path, ir, size) in files {
        dirs.entry(path.parent().unwrap().to_owned())
            .or_default()
            .push(Group {
                size,
                modules: vec![ir],
            });
    }
    let min = target / 2;
    let max = target + min;
    let mut done = Vec::new();
    // A path sorts after its ancestors, so all children finish before their parent.
    while let Some((path, parts)) = dirs.pop_last() {
        let mut current = Group::default();
        for mut part in parts {
            if part.size > max {
                done.push(part);
                continue;
            }
            if current.size >= min
                && (current.size + part.size > max
                    || (current.size + part.size).abs_diff(target) > current.size.abs_diff(target))
            {
                done.push(std::mem::take(&mut current));
            } else if current.size + part.size > max {
                done.push(part);
                continue;
            }
            current.size += part.size;
            current.modules.append(&mut part.modules);
        }
        if current.modules.is_empty() {
            continue;
        }
        if current.size < min
            && let Some(parent) = path.parent()
        {
            dirs.entry(parent.to_owned()).or_default().push(current);
        } else {
            done.push(current);
        }
    }
    done.into_iter().map(|g| g.modules).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn siblings_keep_full_groups_and_promote_small_tails() {
        let files = [
            ("src/a/a", 'a', 60),
            ("src/a/b", 'b', 40),
            ("src/a/c", 'c', 30),
            ("src/b/a", 'd', 190),
            ("src/b/b", 'e', 35),
            ("src/c/a", 'f', 65),
        ];
        let groups = partition(
            files
                .into_iter()
                .map(|(p, c, n)| (p.into(), c.to_string().repeat(n))),
            100,
        );
        let mut names: Vec<String> = groups
            .iter()
            .map(|g| {
                let mut names: Vec<_> = g.iter().map(|ir| ir.chars().next().unwrap()).collect();
                names.sort();
                names.into_iter().collect()
            })
            .collect();
        names.sort();
        assert_eq!(names, ["ab", "ce", "d", "f"]);
    }
}
