//! Project-local CGUs. A checksummed symbol index commits each set of files last.
use super::{BuildOptions, BuildPlan, NodeResult, Target, documentation, io};
use crate::artifacts::{self, cache, content_hash, semantic_hash, to_binary};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
};

pub(super) struct Slot {
    group: usize,
    pub path: PathBuf,
    pub ir: OnceLock<String>,
}

fn slots(plan: &BuildPlan, groups: &[Vec<usize>]) -> Vec<Option<Slot>> {
    let mut slots: Vec<_> = plan.targets.iter().map(|_| None).collect();
    for (group, ids) in groups.iter().enumerate() {
        let key = ids
            .iter()
            .map(|&i| plan.targets[i].module_name.as_str())
            .collect::<Vec<_>>()
            .join("\0");
        let path = PathBuf::from(content_hash(key.as_bytes()))
            .with_extension(mlc_manifest::SYMBOL_EXTENSION);
        for &id in ids {
            slots[id] = Some(Slot {
                group,
                path: path.clone(),
                ir: OnceLock::new(),
            });
        }
    }
    slots
}

#[derive(Serialize, Deserialize)]
struct Index {
    key: String,
    object: String,
    templates: Option<String>,
    docs: Option<String>,
    members: std::collections::BTreeMap<String, Member>,
}

#[derive(Serialize, Deserialize)]
struct Member {
    symbols: std::ops::Range<usize>,
    templates: Option<std::ops::Range<usize>>,
    docs: Option<std::ops::Range<usize>>,
}

fn append(out: &mut Vec<u8>, data: &[u8]) -> std::ops::Range<usize> {
    let start = out.len();
    out.extend_from_slice(data);
    start..out.len()
}

fn digest(bytes: &[u8]) -> Option<String> {
    (!bytes.is_empty()).then(|| content_hash(bytes))
}

fn valid(path: &Path, expected: &str) -> Result<bool, String> {
    match fs::read(path) {
        Ok(bytes) => Ok(content_hash(&bytes) == expected),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn publish_optional(path: &Path, data: &[u8]) -> Result<(), String> {
    if !data.is_empty() {
        return artifacts::write_cache(path, data);
    }
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

struct Output {
    path: PathBuf,
    object: PathBuf,
    hash: String,
    hit: bool,
}

fn compile(
    plan: &BuildPlan,
    options: &BuildOptions,
    ids: &[usize],
    slots: &[Option<Slot>],
    results: &[OnceLock<NodeResult>],
    publications: &io::Batch,
) -> Result<Output, String> {
    let symbol = options
        .output
        .join(".cgu")
        .join(&slots[ids[0]].as_ref().unwrap().path);
    let object = symbol.with_extension(mlc_manifest::object_extension(&options.target));
    let generic = symbol.with_extension(mlc_manifest::GENERIC_EXTENSION);
    let docs = symbol.with_extension(mlc_manifest::DOC_EXTENSION);
    let keys: Vec<_> = ids
        .iter()
        .map(|&id| {
            let meta = &results[id]
                .get()
                .unwrap()
                .artifact()
                .unwrap()
                .manifest
                .config;
            (&meta.module_name, &meta.source_file, &meta.build_key)
        })
        .collect();
    let key = semantic_hash(&keys)?;
    let previous = match fs::read(&symbol) {
        Ok(bytes) => cache::verified_payload(&bytes).and_then(read_index),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("{}: {e}", symbol.display())),
    };
    if let Some(index) = previous
        && index.key == key
        && valid(&object, &index.object)?
        && match index.templates.as_ref() {
            Some(hash) => valid(&generic, hash)?,
            None => true,
        }
        && match index.docs.as_ref() {
            Some(hash) => valid(&docs, hash)?,
            None => true,
        }
    {
        return Ok(Output {
            path: symbol,
            object,
            hash: index.object,
            hit: true,
        });
    }
    let inputs = ids
        .iter()
        .map(|&id| slots[id].as_ref().unwrap().ir.get().unwrap().as_str());
    let bytes = crate::llvm::emit_group(&options.target, inputs, options.mode)
        .map_err(|e| e.to_string())?;
    let hash = content_hash(&bytes);
    let mut symbols = vec![0; 64];
    let mut templates = Vec::new();
    let mut documentation = Vec::new();
    let mut members = std::collections::BTreeMap::new();
    for &id in ids {
        let artifact = results[id].get().unwrap().artifact().unwrap();
        let target = &plan.targets[id];
        let template = artifact.templates.as_ref().map(to_binary).transpose()?;
        let doc = documentation::encode(target)?;
        members.insert(
            target.module_name.clone(),
            Member {
                symbols: append(&mut symbols, &to_binary(&artifact.manifest)?),
                templates: template.map(|data| append(&mut templates, &data)),
                docs: doc.map(|data| append(&mut documentation, &data)),
            },
        );
    }
    let index = Index {
        key,
        object: hash.clone(),
        templates: digest(&templates),
        docs: digest(&documentation),
        members,
    };
    let idx = to_binary(&index)?;
    symbols.extend_from_slice(&idx);
    symbols.extend_from_slice(&(idx.len() as u64).to_le_bytes());
    let (header, payload) = symbols.split_at_mut(64);
    header.copy_from_slice(content_hash(payload).as_bytes());
    let output = Output {
        path: symbol.clone(),
        object: object.clone(),
        hash,
        hit: false,
    };
    publications.submit(move || {
        artifacts::write_cache(&object, &bytes)?;
        publish_optional(&generic, &templates)?;
        publish_optional(&docs, &documentation)?;
        artifacts::write_cache(&symbol, &symbols)
    })?;
    Ok(output)
}

fn read_index(payload: &[u8]) -> Option<Index> {
    let (bytes, len) = payload.split_last_chunk::<8>()?;
    let start = bytes
        .len()
        .checked_sub(usize::try_from(u64::from_le_bytes(*len)).ok()?)?;
    artifacts::from_binary(&bytes[start..]).ok()
}

struct Group {
    ids: Vec<usize>,
    remaining: AtomicUsize,
    output: OnceLock<Result<Output, String>>,
}

pub(super) struct Batches<'a> {
    plan: &'a BuildPlan,
    options: &'a BuildOptions,
    slots: Vec<Option<Slot>>,
    groups: Vec<Group>,
    publications: io::Batch,
}

impl<'a> Batches<'a> {
    pub fn new(
        plan: &'a BuildPlan,
        options: &'a BuildOptions,
        groups: Vec<Vec<usize>>,
    ) -> Result<Option<Self>, String> {
        if groups.is_empty() {
            return Ok(None);
        }
        fs::create_dir_all(options.output.join(".cgu")).map_err(|e| e.to_string())?;
        Ok(Some(Self {
            plan,
            options,
            slots: slots(plan, &groups),
            groups: groups
                .into_iter()
                .map(|ids| Group {
                    remaining: AtomicUsize::new(ids.len()),
                    ids,
                    output: OnceLock::new(),
                })
                .collect(),
            publications: io::Batch::new()?,
        }))
    }

    pub fn slot(&self, id: usize) -> Option<&Slot> {
        self.slots[id].as_ref()
    }

    // Only successful members participate. A failed or blocked member keeps
    // this group unscheduled without making any worker wait for it.
    pub fn ready(&self, id: usize) -> Option<usize> {
        let index = self.slot(id)?.group;
        (self.groups[index].remaining.fetch_sub(1, Ordering::AcqRel) == 1).then_some(index)
    }

    pub fn emit(&self, index: usize, results: &[OnceLock<NodeResult>]) {
        let group = &self.groups[index];
        let output = compile(
            self.plan,
            self.options,
            &group.ids,
            &self.slots,
            results,
            &self.publications,
        );
        assert!(group.output.set(output).is_ok(), "CGU scheduled twice");
    }

    pub fn finish(
        self,
        results: &mut [NodeResult],
        completed: &(impl Fn(&Target, &NodeResult) + Sync),
    ) -> Result<(), String> {
        self.publications.finish()?;
        let plan = self.plan;
        for group in self.groups {
            if group.remaining.into_inner() != 0 {
                for id in group.ids {
                    completed(&plan.targets[id], &results[id]);
                }
                continue;
            }
            let out = group
                .output
                .into_inner()
                .expect("CGU task did not finish")?;
            let ids = group.ids;
            for id in ids {
                let NodeResult::Built(mut artifact) =
                    std::mem::replace(&mut results[id], NodeResult::Builtin)
                else {
                    unreachable!()
                };
                artifact.path = out.path.clone();
                artifact.object = Some(out.object.clone());
                artifact.object_hash = Some(out.hash.clone());
                results[id] = if out.hit {
                    NodeResult::Cached(artifact)
                } else {
                    NodeResult::Built(artifact)
                };
                completed(&plan.targets[id], &results[id]);
            }
        }
        Ok(())
    }
}
