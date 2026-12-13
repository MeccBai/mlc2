use super::*;
use crate::{
    artifacts::{
        self, ArtifactPaths, DependencyHash, FORMAT_VERSION, GenericBundle, Manifest, ObjectMode,
    },
    plan::TargetInput,
};
use std::{collections::BTreeMap, fs};

pub(super) fn run(
    target: &Target,
    dependencies: &[&Artifact],
    options: &BuildOptions,
    compile: impl FnOnce(CompileRequest<'_>) -> Result<CompileOutput, String>,
) -> Result<NodeResult, String> {
    let mut timing = crate::timing::Timer::new(&target.module_name);
    let hashes: BTreeMap<String, DependencyHash> = dependencies
        .iter()
        .map(|artifact| {
            Ok((
                artifact.manifest.config.module_name.clone(),
                artifact.manifest.dependency_hash()?,
            ))
        })
        .collect::<Result<_, String>>()?;
    if let TargetInput::Declaration(_) = &target.input {
        let artifact = artifacts::load(&target.file)?;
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
        timing.mark("declaration");
        return Ok(NodeResult::Declaration(artifact));
    }
    let TargetInput::Source { text, module, .. } = &target.input else {
        unreachable!()
    };
    let file_hash = artifacts::content_hash(text.as_bytes());
    let module_options = options.module_options.get(&target.module_name);
    let optimize = module_options
        .map(|module| module.optimize)
        .unwrap_or(options.optimize);
    let compiler_options = module_options
        .map(|module| &module.compiler_options)
        .unwrap_or(&options.compiler_options);
    let build_key = artifacts::semantic_hash(&(
        &options.target,
        &options.compiler_id,
        optimize,
        optimize.then_some(crate::llvm::OPTIMIZATION_PIPELINE),
        compiler_options,
        options.module_fingerprints.get(&target.module_name),
        &file_hash,
        &hashes,
    ))?;
    let stems = if target.artifact_stems.is_empty() {
        vec![super::safe_stem(&options.output, &target.module_name)?]
    } else {
        target.artifact_stems.clone()
    };
    for stem in &stems {
        let paths = ArtifactPaths::new(stem, &options.target);
        if let Ok(artifact) = artifacts::load(&paths.manifest) {
            if artifact.manifest.config.build_key == build_key
                && artifact.manifest.config.object == ObjectMode::Source
                && artifact.manifest.config.source_file == target.file.to_string_lossy()
            {
                super::documentation::publish(target, &artifact.path)?;
                timing.mark("cached");
                return Ok(NodeResult::Cached(artifact));
            }
        }
    }
    timing.mark("lookup");
    let (stem, warnings) = super::storage::writable_stem(&stems)?;
    let paths = ArtifactPaths::new(&stem, &options.target);
    let inputs: Vec<_> = dependencies.iter().copied().cloned().collect();
    let compiled = compile(CompileRequest {
        target,
        dependencies: &inputs,
        options,
    })?;
    if compiled.global_init.is_some() && compiled.ir.is_none() {
        return Err("Global initialization entry requires generated IR".into());
    }
    let mut manifest = Manifest::source_interface(module, hashes, compiled.global_init)?;
    if !compiled.return_sources.is_empty() {
        manifest.symbols.return_sources = compiled.return_sources;
        manifest.config.symbols_hash = manifest.computed_symbols_hash()?;
    }
    let templates = artifacts::has_templates(module).then(|| GenericBundle {
        format_version: FORMAT_VERSION,
        source_file: target.file.to_string_lossy().into_owned(),
        module_name: target.module_name.clone(),
        module: module.clone(),
    });
    manifest.config.source_file = target.file.to_string_lossy().into_owned();
    manifest.config.module_name = target.module_name.clone();
    manifest.config.file_hash = file_hash;
    manifest.config.build_key = build_key;
    manifest.config.target = options.target.clone();
    timing.mark("metadata");
    let object = if let Some(ir) = compiled.ir {
        let root = paths.object.parent().ok_or("Object has no parent")?;
        fs::create_dir_all(root).map_err(|e| e.to_string())?;
        // The LLVM machine is created and destroyed on this worker, never shared.
        let path = tempfile::NamedTempFile::new_in(root)
            .map_err(|e| e.to_string())?
            .into_temp_path();
        crate::llvm::IrCompiler::with_optimization(&options.target, optimize)
            .map_err(|e| e.to_string())?
            .emit(ir, &path)
            .map_err(|e| e.to_string())?;
        Some(fs::read(&path).map_err(|e| e.to_string())?)
    } else {
        None
    };
    timing.mark("emit");
    let mut artifact = super::storage::publish(
        &stems,
        &stem,
        manifest,
        templates,
        object.as_deref(),
        &options.target,
    )?;
    super::documentation::publish(target, &artifact.path)?;
    artifact.warnings.splice(0..0, warnings);
    timing.mark("publish");
    Ok(NodeResult::Built(artifact))
}
