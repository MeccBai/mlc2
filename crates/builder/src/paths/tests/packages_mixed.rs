use super::*;

#[test]
fn mixed_package_selects_requested_modules_and_respects_dependency_scope() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mix = root.join("packages/mix/1.0.0");
    let source = mix.join("source");
    let base = root.join("packages/base/1.0.0/source");
    fs::create_dir_all(&base).unwrap();
    fs::write(base.join("base.mml"), "export func base() {}").unwrap();
    fs::create_dir_all(source.join("mix")).unwrap();
    fs::write(source.join("mix.mml"), "import mix::detail; import base;").unwrap();
    fs::write(source.join("mix/unrelated.mml"), "invalid source").unwrap();
    fs::write(source.join("mix/detail.mml"), "invalid source").unwrap();
    let specific = source.join("targets").join(HOST_TRIPLET).join("mix");
    fs::create_dir_all(&specific).unwrap();
    fs::write(specific.join("detail.mml"), "export func detail() {}").unwrap();
    for name in ["fast", "slow"] {
        let dir = mix.join("debug").join(name);
        fs::create_dir_all(dir.join("modules/mix")).unwrap();
        fs::write(dir.join(format!("{name}.lib")), []).unwrap();
        fs::write(dir.join(format!("modules/mix/{name}.sym")), []).unwrap();
    }
    fs::write(mix.join("debug/slow/slow.dll"), []).unwrap();
    fs::write(
        root.join("packages/packages.toml"),
        format!(
            r#"
[[Packages]]
Name = "base"
Version = "1.0.0"
Public = ["base"]
[Packages.Source]
[[Packages]]
Name = "mix"
Version = "1.0.0"
Public = ["mix", "mix::fast", "mix::slow"]
Requires = [{{Name="base", Version="1.0.0"}}]
[Packages.Source]
[[Packages.Debug.Targets]]
Name = "fast"
Type = "Static"
Triplet = "{HOST_TRIPLET}"
Library = "fast.lib"
[[Packages.Debug.Targets]]
Name = "slow"
Type = "Shared"
Triplet = "{HOST_TRIPLET}"
Library = "slow.lib"
Runtime = "slow.dll"
"#
        ),
    )
    .unwrap();

    let mut paths =
        PathResolver::standalone(&root.join("mlc.exe"), root, &GlobalConfig::default()).unwrap();
    paths.package_root = root.to_owned();
    paths.requirements = vec![packages::Requirement {
        name: "mix".into(),
        version: "1.0.0".into(),
        kind: packages::PackageType::Package,
    }];
    paths.resolve_packages().unwrap();
    let main = root.join("main.mml");
    fs::write(&main, "import mix; func main() {}").unwrap();
    fs::write(root.join("base.mml"), "invalid source").unwrap();
    let plan = BuildPlan::discover_with_paths(&main, &paths).unwrap();
    assert_eq!(plan.targets.len(), 4);
    let detail = plan
        .targets
        .iter()
        .find(|t| t.module_name == "mix::detail")
        .unwrap();
    assert_eq!(
        detail.file,
        specific.join("detail.mml").canonicalize().unwrap()
    );
    assert!(!detail.project_source);
    assert_eq!(
        detail.artifact_stems,
        [paths.output.join("packages/mix/detail")]
    );
    let import = |path: &str| {
        paths.package_import(
            &main,
            &mlc_syntax::ImportModule::new(path.split("::").map(String::from).collect(), false),
        )
    };
    for name in ["fast", "slow"] {
        assert_eq!(
            import(&format!("mix::{name}")).unwrap().unwrap(),
            mix.join(format!("debug/{name}/modules/mix/{name}.sym"))
                .canonicalize()
                .unwrap()
        );
    }
    assert!(import("mix::detail").unwrap_err().contains("non-public"));
    assert!(import("base").unwrap_err().contains("direct dependency"));
    fs::write(source.join("mix/fast.mml"), "").unwrap();
    assert!(import("mix::fast").unwrap_err().contains("Ambiguous"));
}
