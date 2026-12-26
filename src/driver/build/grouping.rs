//! Full-build benchmark only. No persistent objects or symbol caches.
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

#[derive(Default)]
struct Group {
    size: usize,
    modules: Vec<String>,
}

pub(super) fn partition(
    inputs: impl Iterator<Item = (PathBuf, String)>,
    target: usize,
) -> Vec<Vec<String>> {
    let mut dirs = BTreeMap::<PathBuf, Vec<Group>>::new();
    let mut files: Vec<_> = inputs.collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let total: usize = files.iter().map(|(_, ir)| ir.len()).sum();
    for (path, ir) in files {
        dirs.entry(path.parent().unwrap().to_owned())
            .or_default()
            .push(Group {
                size: ir.len(),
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
    let sizes = done.iter().map(|g| g.size);
    eprintln!(
        "[cgu] count={} bytes={} min={} max={}",
        done.len(),
        total,
        sizes.clone().min().unwrap_or(0),
        sizes.max().unwrap_or(0)
    );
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
