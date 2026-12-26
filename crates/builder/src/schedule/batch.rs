//! Project-local CGUs. A checksummed symbol index commits each set of files last.
use super::{BuildOptions, BuildPlan, NodeResult, Target, documentation, io};
use crate::artifacts::{self, cache, content_hash, semantic_hash, to_binary};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::OnceLock,
};

pub(super) struct Slot {
    pub path: PathBuf,
    pub ir: OnceLock<String>,
}

pub(super) fn slots(plan: &BuildPlan, groups: &[Vec<usize>]) -> Vec<Option<Slot>> {
    let mut slots: Vec<_> = plan.targets.iter().map(|_| None).collect();
    for ids in groups {
        let key = ids
            .iter()
            .map(|&i| plan.targets[i].module_name.as_str())
            .collect::<Vec<_>>()
            .join("\0");
        let path = PathBuf::from(content_hash(key.as_bytes()))
            .with_extension(mlc_manifest::SYMBOL_EXTENSION);
        for &id in ids {
            slots[id] = Some(Slot {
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
    results: &[NodeResult],
    io: Option<&io::Gate>,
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
            let meta = &results[id].artifact().unwrap().manifest.config;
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
        let artifact = results[id].artifact().unwrap();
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
    let _permit = io.map(io::Gate::acquire);
    artifacts::write_cache(&object, &bytes)?;
    publish_optional(&generic, &templates)?;
    publish_optional(&docs, &documentation)?;
    artifacts::write_cache(&symbol, &symbols)?;
    Ok(Output {
        path: symbol,
        object,
        hash,
        hit: false,
    })
}

fn read_index(payload: &[u8]) -> Option<Index> {
    let (bytes, len) = payload.split_last_chunk::<8>()?;
    let start = bytes
        .len()
        .checked_sub(usize::try_from(u64::from_le_bytes(*len)).ok()?)?;
    artifacts::from_binary(&bytes[start..]).ok()
}

pub(super) fn finish(
    plan: &BuildPlan,
    options: &BuildOptions,
    groups: Vec<Vec<usize>>,
    slots: Vec<Option<Slot>>,
    results: &mut [NodeResult],
    io: Option<&io::Gate>,
    completed: &(impl Fn(&Target, &NodeResult) + Sync),
) -> Result<(), String> {
    fs::create_dir_all(options.output.join(".cgu")).map_err(|e| e.to_string())?;
    let outputs = groups
        .par_iter()
        .map(|ids| compile(plan, options, ids, &slots, results, io))
        .collect::<Result<Vec<_>, _>>()?;
    for (ids, out) in groups.into_iter().zip(outputs) {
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
