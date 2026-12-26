use super::*;
use crate::{
    artifacts::{self, ArtifactPaths, DependencyHash, Manifest, ObjectMode},
    plan::TargetInput,
};
use std::{collections::BTreeMap, fs};

pub(super) fn run(
    target: &Target,
    dependencies: &[&Dependency],
    options: &BuildOptions,
    directories: &directories::Directories,
    batch: Option<&super::batch::Slot>,
    io: Option<&io::Gate>,
    compile: impl FnOnce(CompileRequest<'_>) -> Result<CompileOutput, String>,
    publish: impl FnOnce(Dependency),
) -> Result<NodeResult, String> {
    let release = |manifest: &Manifest| -> Result<(), String> {
        publish(Dependency {
            module_name: manifest.config.module_name.clone(),
            hash: manifest.dependency_hash()?,
        });
        Ok(())
    };
    let mut timing = crate::timing::Timer::new(&target.module_name);
    let hashes: BTreeMap<String, DependencyHash> = dependencies
        .iter()
        .map(|dep| (dep.module_name.clone(), dep.hash.clone()))
        .collect();
    if let TargetInput::Declaration(artifact) = &target.input {
        if artifact.manifest.config.object == ObjectMode::Source
            && artifact.manifest.config.dependencies != hashes
        {
            return Err(
                "Prebuilt declarations have changed dependencies; rebuild their source".into(),
            );
        }
        if !artifact.manifest.config.target.is_empty()
            && artifact.manifest.config.target != options.target
        {
            return Err("Prebuilt object target does not match build target".into());
        }
        release(&artifact.manifest)?;
        timing.mark("declaration");
        return Ok(NodeResult::Declaration((**artifact).clone()));
    }
    let TargetInput::Source { text, module, .. } = &target.input else {
        unreachable!()
    };
    let file_hash = artifacts::content_hash(text.as_bytes());
    let ctfe = target
        .ctfe
        .as_ref()
        .map(|path| fs::read(path).map_err(|error| format!("{}: {error}", path.display())))
        .transpose()?;
    let ctfe_hash = ctfe.as_deref().map(artifacts::content_hash);
    let module_options = options.module_options.get(&target.module_name);
    let mode = module_options
        .map(|module| module.mode)
        .unwrap_or(options.mode);
    let optimize = mode.optimized();
    let compiler_options = module_options
        .map(|module| &module.compiler_options)
        .unwrap_or(&options.compiler_options);
    let build_key = artifacts::semantic_hash(&(
        &options.target,
        &options.compiler_id,
        mode,
        optimize.then_some(crate::llvm::OPTIMIZATION_PIPELINE),
        compiler_options,
        options.module_fingerprints.get(&target.module_name),
        &file_hash,
        &hashes,
    ))?;
    let stems = if batch.is_some() {
        Vec::new()
    } else if target.artifact_stems.is_empty() {
        vec![super::safe_stem(&options.output, &target.module_name)?]
    } else {
        target.artifact_stems.clone()
    };
    for stem in &stems {
        let paths = ArtifactPaths::new(stem, &options.target);
        if let Ok(mut artifact) = artifacts::load(&paths.manifest) {
            if artifact.manifest.config.build_key == build_key
                && artifact.manifest.config.object == ObjectMode::Source
                && artifact.manifest.config.source_file == target.file.to_string_lossy()
            {
                if let Some(bytes) = ctfe.as_deref() {
                    let _permit = io.map(io::Gate::acquire);
                    if artifacts::refresh_ctfe(&mut artifact, bytes).is_err() {
                        continue;
                    }
                }
                release(&artifact.manifest)?;
                let _permit = io.map(io::Gate::acquire);
                super::documentation::publish(target, &artifact.path)?;
                timing.mark("cached");
                return Ok(NodeResult::Cached(artifact));
            }
        }
    }
    timing.mark("lookup");
    let compiled = compile(CompileRequest {
        target,
        dependencies,
        options,
    })?;
    if compiled.global_init.is_some() && compiled.ir.is_none() {
        return Err("Global initialization entry requires generated IR".into());
    }
    let (mut manifest, templates) = Manifest::source_artifacts(
        module,
        &target.usings,
        hashes,
        compiled.global_init,
        target.file.to_string_lossy().into_owned(),
        target.module_name.clone(),
    )?;
    if manifest.symbols.summary != compiled.summary {
        manifest.symbols.summary = compiled.summary;
        manifest
            .symbols
            .summary
            .using_table
            .clone_from(&target.usings);
        manifest.config.symbols_hash = manifest.computed_symbols_hash()?;
    }
    manifest.config.file_hash = file_hash;
    manifest.config.ctfe_hash = ctfe_hash;
    manifest.config.build_key = build_key;
    manifest.config.target = options.target.clone();
    // The dependency fingerprint excludes object paths, hashes and CTFE sidecars.
    release(&manifest)?;
    timing.mark("metadata");
    if let Some(slot) = batch {
        slot.ir
            .set(compiled.ir.expect("grouped source has IR"))
            .unwrap();
        return Ok(NodeResult::Built(Artifact {
            shared: false,
            warnings: vec![],
            path: slot.path.clone(),
            manifest,
            templates,
            object: None,
            object_hash: None,
            source_text: Some(text.as_str().into()),
        }));
    }
    let object = compiled
        .ir
        .map(|ir| crate::llvm::emit_cached_object(&options.target, ir, mode))
        .transpose()
        .map_err(|e| e.to_string())?;
    timing.mark("emit");
    let _permit = io.map(io::Gate::acquire);
    if io.is_some() {
        timing.mark("io_wait");
    }
    let (stem, warnings) = directories.select(&stems)?;
    let mut artifact = super::storage::publish(
        &stems,
        stem,
        manifest,
        templates,
        object.as_deref(),
        ctfe.as_deref(),
        &options.target,
        text,
    )?;
    super::documentation::publish(target, &artifact.path)?;
    artifact.warnings.splice(0..0, warnings);
    timing.mark("publish");
    Ok(NodeResult::Built(artifact))
}
