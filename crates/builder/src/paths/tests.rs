use super::*;
use crate::{
    plan::BuildPlan,
    schedule::{self, BuildOptions, CompileOutput},
};
use std::fs;
mod packages_mixed;
mod universal;

#[test]
fn driver_requirements_are_host_only_and_local_versions_take_priority() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    let config = r#"
[Project]
Name="demo"
Version="1.0.0"
OutputDir="out"
Triplet="foreign"
[[Project.Targets]]
Name="app"
Entry="main.mml"
Type="bin"
[[Project.Targets.Requires]]
Name="gen"
Version="1.0.0"
Type="Driver"
"#;
    let local = r#"
[[Project.Targets]]
Name="gen"
Entry="gen.mml"
Type="driver"
"#;
    let resolve = |manifest: &str| {
        fs::write(root.join("Project.toml"), manifest).unwrap();
        let mut paths = PathResolver::new(
            &root.join("mlc.exe"),
            root,
            Some("app"),
            &GlobalConfig::default(),
        )
        .unwrap();
        paths.package_root = root.to_owned();
        paths.resolve_packages().map(|_| paths)
    };
    let dir = root.join("packages/gen/1.0.0/release/gen");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        root.join("packages/packages.toml"),
        format!(
            r#"
[[Packages]]
Name="gen"
Version="1.0.0"
[[Packages.Release.Targets]]
Name="gen"
Type="Driver"
Library="gen.dll"
Symbols="gen.sym"
Triplet="{HOST_TRIPLET}"
"#
        ),
    )
    .unwrap();
    fs::write(dir.join("gen.dll"), b"library").unwrap();
    assert!(resolve(config).unwrap_err().contains("contract"));
    fs::write(dir.join("gen.sym"), b"symbol").unwrap();
    let installed = resolve(config).unwrap();
    assert!(installed.packages.is_empty());
    assert_eq!(installed.drivers["gen"], dir.join("gen.dll"));
    let project = resolve(&format!("{config}{local}")).unwrap();
    assert_eq!(project.drivers["gen"], project.driver_library("gen"));
    assert_eq!(project.local_drivers["gen"], root.join("gen.mml"));
}

fn project(root: &Path) {
    fs::write(root.join("Project.toml"), "[Project]\nName='demo'\nVersion='1'\nOutputDir='build'\nTriplet='project-triplet'\nLibDirs=['project-lib']\nLibCacheDir='project-cache'\n[[Project.Targets]]\nName='app'\nEntry='main.mml'\nType='bin'\nTriplet='target-triplet'\nLibDirs=['target-lib']\nLibCacheDir='target-cache'").unwrap();
}

#[test]
fn standard_package_mode_follows_source_origin() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    let library = root.path().join("library");
    fs::create_dir_all(project.join("std")).unwrap();
    fs::create_dir_all(&library).unwrap();
    let mut paths = PathResolver::standalone(
        &root.path().join("mlc.exe"),
        &project,
        &GlobalConfig::default(),
    )
    .unwrap();
    paths.configure_output(project.join("out"), BuildMode::Default);
    let package: packages::Package = toml::from_str(concat!(
        "Name='std'\nVersion='",
        env!("CARGO_PKG_VERSION"),
        "'\n[Source]"
    ))
    .unwrap();
    paths.toolchain_packages.push(packages::Resolved {
        requirement: packages::Requirement {
            name: "std".into(),
            version: package.version.clone(),
            kind: packages::PackageType::Source,
        },
        target: None,
        package,
        root: library.clone(),
        symbols: library.clone(),
        library: None,
        runtime: None,
        profile: BuildMode::Debug,
    });
    let local = project
        .join("std/atomic.mml")
        .parent()
        .unwrap()
        .canonicalize()
        .unwrap()
        .join("atomic.mml");
    let installed = library.canonicalize().unwrap().join("atomic.mml");
    assert_eq!(paths.source_mode(&local), BuildMode::Default);
    assert_eq!(paths.source_mode(&installed), BuildMode::Debug);
    let paths = paths.discovery_paths();
    assert_eq!(
        paths.artifact_stems(&local, "std::atomic").unwrap().len(),
        1
    );
    assert!(
        paths.artifact_stems(&installed, "std::atomic").unwrap()[0]
            .starts_with(library.join(".compiled/objects/debug"))
    );
}

#[test]
fn standalone_ignores_even_malformed_project_configuration() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("Project.toml"), "invalid toml [").unwrap();
    let exe = root.path().join("install/mlc.exe");
    let paths = PathResolver::standalone(&exe, root.path(), &GlobalConfig::default()).unwrap();
    assert_eq!(paths.triplet, HOST_TRIPLET);
    assert_eq!(
        paths.output,
        root.path().join("build/objects/default").join(HOST_TRIPLET)
    );
    assert_eq!(paths.imports.lib_dirs, Vec::<PathBuf>::new());
}

#[test]
fn target_overrides_project_and_global_paths() {
    let root = tempfile::tempdir().unwrap();
    project(root.path());
    let global = GlobalConfig {
        lib_dirs: Some(vec![root.path().join("global-lib")]),
        lib_cache_dir: Some(root.path().join("global-cache")),
    };
    let exe = root.path().join("install/mlc.exe");
    let target = PathResolver::new(&exe, root.path(), Some("app"), &global).unwrap();
    assert_eq!(target.triplet, "target-triplet");
    assert_eq!(
        target.imports.lib_dirs,
        vec![root.path().join("target-lib/target-triplet")]
    );
    assert_eq!(
        target.lib_cache,
        Some(root.path().join("target-cache/default/target-triplet"))
    );
    assert_eq!(
        target.output,
        root.path().join("build/objects/default/target-triplet")
    );
    let project = PathResolver::new(&exe, root.path(), None, &global).unwrap();
    assert_eq!(project.triplet, "project-triplet");
    assert_eq!(
        project.imports.lib_dirs,
        vec![root.path().join("project-lib/project-triplet")]
    );
    assert!(PathResolver::new(&exe, root.path(), Some("unknown"), &global).is_err());
}

#[test]
fn global_config_paths_are_relative_to_config_file() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("config.toml");
    assert!(GlobalConfig::load(&path).unwrap().lib_dirs.is_none());
    fs::write(&path, "LibDirs=['lib']\nLibCacheDir='cache'").unwrap();
    let global = GlobalConfig::load(&path).unwrap();
    let paths =
        PathResolver::new(&root.path().join("mlc.exe"), root.path(), None, &global).unwrap();
    assert_eq!(paths.triplet, HOST_TRIPLET);
    assert_eq!(
        paths.imports.lib_dirs,
        vec![root.path().join("lib").join(HOST_TRIPLET)]
    );
    assert_eq!(
        paths.lib_cache,
        Some(root.path().join("cache/default").join(HOST_TRIPLET))
    );
    fs::write(path, "LibDirs=42").unwrap();
    assert!(GlobalConfig::load(&root.path().join("config.toml")).is_err());
}

#[test]
fn default_layout_and_triplet_validation() {
    let root = tempfile::tempdir().unwrap();
    let paths = PathResolver::new(
        &root.path().join("mlc.exe"),
        root.path(),
        None,
        &GlobalConfig::default(),
    )
    .unwrap();
    assert_eq!(paths.imports.lib_dirs, Vec::<PathBuf>::new());
    assert_eq!(
        paths.lib_fallback,
        root.path()
            .join("build/objects/default")
            .join(HOST_TRIPLET)
            .join("lib")
    );
    for value in ["", "..", "../../bad", "x\\bad", "C:bad"] {
        assert!(validate_triplet(value).is_err());
    }
}

#[test]
fn imports_and_cache_fallback_are_target_specific() {
    let root = tempfile::tempdir().unwrap();
    project(root.path());
    let lib = root.path().join("target-lib/target-triplet");
    fs::create_dir_all(&lib).unwrap();
    fs::write(lib.join("leaf.mml"), "export func leaf() {}").unwrap();
    fs::write(root.path().join("main.mml"), "import leaf; func main() {}").unwrap();
    // A file where a cache directory is expected deterministically simulates write failure.
    fs::write(root.path().join("target-cache"), "blocked").unwrap();
    let paths = PathResolver::new(
        &root.path().join("mlc.exe"),
        root.path(),
        Some("app"),
        &GlobalConfig::default(),
    )
    .unwrap();
    let plan = BuildPlan::discover_with_paths(&root.path().join("main.mml"), &paths).unwrap();
    let options = BuildOptions {
        mode: Default::default(),
        module_options: Default::default(),
        output: paths.output.clone(),
        target: paths.triplet.clone(),
        compiler_id: "test".into(),
        compiler_options: vec![],
        module_fingerprints: Default::default(),
        workers: 2,
    };
    let report = schedule::build(plan.clone(), options.clone(), |_| {
        Ok(CompileOutput {
            summary: Default::default(),
            ir: None,
            global_init: None,
        })
    })
    .unwrap();
    assert!(report.succeeded(), "{:?}", report.results);
    assert_eq!(report.warnings.len(), 1);
    assert!(paths.output.join("main.sym").is_file());
    assert!(paths.lib_fallback.join("leaf.sym").is_file());
    let cached = schedule::build(plan, options, |_| Err("must reuse cache".into())).unwrap();
    assert!(cached.succeeded());
}

#[test]
fn project_build_modes_follow_target_then_project_precedence() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("Project.toml"), "[Project]\nName='demo'\nVersion='1'\nOutputDir='build'\nMode='debug'\n[[Project.Targets]]\nName='app'\nEntry='main.mml'\nType='bin'\nMode='release'").unwrap();
    let global = GlobalConfig::default();
    let executable = root.path().join("mlc.exe");
    assert_eq!(
        PathResolver::new(&executable, root.path(), None, &global)
            .unwrap()
            .mode,
        crate::project::BuildMode::Debug
    );
    assert_eq!(
        PathResolver::new(&executable, root.path(), Some("app"), &global)
            .unwrap()
            .mode,
        crate::project::BuildMode::Release
    );
    assert_eq!(
        PathResolver::standalone(&executable, root.path(), &global)
            .unwrap()
            .mode,
        crate::project::BuildMode::Default
    );
}

#[test]
fn target_profile_overrides_legacy_modes_and_selects_output_layout() {
    use crate::project::BuildMode;
    let root = tempfile::tempdir().unwrap();
    let executable = root.path().join("mlc.exe");
    for mode in [
        BuildMode::Default,
        BuildMode::Debug,
        BuildMode::Release,
        BuildMode::RelWithInfo,
    ] {
        let project = format!(
            "[Project]\nName='demo'\nVersion='1'\nOutputDir='out'\nMode='debug'\n\
             [[Project.Targets]]\nName='app'\nEntry='main.mml'\nType='bin'\n\
             Mode='release'\nProfile='{}'",
            mode.directory()
        );
        fs::write(root.path().join("Project.toml"), project).unwrap();
        let paths = PathResolver::new(
            &executable,
            root.path(),
            Some("app"),
            &GlobalConfig::default(),
        )
        .unwrap();
        assert_eq!(paths.mode, mode);
        assert_eq!(
            paths.std_mode(),
            if mode.optimized() {
                BuildMode::Release
            } else {
                BuildMode::Debug
            }
        );
        assert_eq!(
            paths.output,
            root.path()
                .join("out/objects")
                .join(mode.directory())
                .join(&paths.triplet)
        );
        assert_eq!(
            PathResolver::standalone(&executable, root.path(), &GlobalConfig::default())
                .unwrap()
                .mode,
            BuildMode::Default
        );
    }
}

#[test]
fn all_four_project_modes_have_independent_optimization_and_debug_settings() {
    use crate::project::BuildMode;
    for (name, expected, optimized, debug) in [
        ("default", BuildMode::Default, false, false),
        ("debug", BuildMode::Debug, false, true),
        ("release", BuildMode::Release, true, false),
        ("rel-with-info", BuildMode::RelWithInfo, true, true),
    ] {
        let parsed: BuildMode =
            toml::from_str::<toml::Value>(&format!("mode='{name}'")).unwrap()["mode"]
                .clone()
                .try_into()
                .unwrap();
        assert_eq!(parsed, expected);
        assert_eq!(parsed.optimized(), optimized);
        assert_eq!(parsed.debug_info(), debug);
    }
}

#[test]
fn safe_profiles_follow_final_mode_and_inherit_individual_flags() {
    use crate::project::{BuildMode, SafeConfig, SafeProfiles};
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("Project.toml"),
        r#"
[Safe]
Divide = false
ArrayBounds = false
[Safe.Debug]
Divide = true
[Safe.Release]
Divide = false
[Project]
Name = "demo"
Version = "1"
OutputDir = "out"
Targets = []
Mode = "release"
"#,
    )
    .unwrap();
    let mut paths = PathResolver::new(
        &root.path().join("mlc.exe"),
        root.path(),
        None,
        &GlobalConfig::default(),
    )
    .unwrap();
    let release = SafeConfig {
        array_bounds: false,
        divide: false,
    };
    assert_eq!(paths.safe(), release);
    for mode in [
        BuildMode::Default,
        BuildMode::Debug,
        BuildMode::RelWithInfo,
        BuildMode::Release,
    ] {
        paths.configure_output(root.path().join("out"), mode);
        let expected = if mode.optimized() {
            release
        } else {
            SafeConfig {
                array_bounds: false,
                ..Default::default()
            }
        };
        assert_eq!(paths.safe(), expected);
    }
    for key in ["MoveCheck", "LifetimeCheck", "BorrowCheck"] {
        for section in ["Safe", "Safe.Debug", "Safe.Release"] {
            for value in [true, false] {
                let source = format!(
                    "[{section}]\n{key} = {value}\n[Project]\nName=\"demo\"\nVersion=\"1\"\nOutputDir=\"out\"\nTargets=[]"
                );
                let error = toml::from_str::<crate::project::ProjectFile>(&source).unwrap_err();
                assert!(
                    error.message().starts_with("[Safe]") && error.message().contains(key),
                    "{error}"
                );
            }
        }
    }
    for invalid in [
        "IntegerOverflow = true",
        "DivisionByZero = false",
        "Divide = 1",
        "[Safe.Debug]\nDivide = 1",
    ] {
        let source = format!(
            "[Safe]\n{invalid}\n[Project]\nName='demo'\nVersion='1'\nOutputDir='out'\nTargets=[]"
        );
        let error = toml::from_str::<crate::project::ProjectFile>(&source).unwrap_err();
        assert!(error.message().starts_with("[Safe]"), "{error}");
    }
    for invalid in [
        "IntegerOverflow = true",
        "DivisionByZero = true",
        "EscapeAnalysis = true",
        "Typo = true",
        "[Debug]\nTypo = true",
        "[Other]\nMoveCheck = false",
    ] {
        assert!(
            toml::from_str::<SafeProfiles>(invalid).is_err(),
            "{invalid}"
        );
    }
}

#[test]
fn discovery_uses_stable_roots_until_the_next_scan() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let library = root.join("lib");
    let package = root.join("pkg");
    fs::create_dir_all(&library).unwrap();
    fs::create_dir_all(&package).unwrap();
    let mut paths =
        PathResolver::standalone(&root.join("mlc.exe"), root, &GlobalConfig::default()).unwrap();
    paths.imports.lib_dirs.push(library.join(HOST_TRIPLET));
    paths.package_identity = Some((package.clone(), "demo".into()));
    let source = library
        .canonicalize()
        .unwrap()
        .join("universal/example.mml");
    let targeted = package
        .canonicalize()
        .unwrap()
        .join("targets")
        .join(HOST_TRIPLET)
        .join("demo/io.mml");
    let snapshot = paths.discovery_paths();
    fs::rename(&library, root.join("lib-renamed")).unwrap();
    fs::rename(&package, root.join("pkg-renamed")).unwrap();
    assert_eq!(
        snapshot.package_module_name(&targeted).as_deref(),
        Some("demo::io")
    );
    assert_eq!(
        snapshot.artifact_stems(&source, "example").unwrap().len(),
        2
    );
    let next = paths.discovery_paths();
    assert_eq!(next.package_module_name(&targeted), None);
    assert_eq!(
        next.artifact_stems(&source, "example").unwrap(),
        [paths.output.join("example")]
    );
}
