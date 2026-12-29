use super::*;
#[test]
fn catalogue_lives_inside_packages_and_never_reads_the_old_root_file() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("packages.toml"), "obsolete root catalogue").unwrap();
    assert!(Registry::load(root.path()).unwrap().packages.is_empty());
    Registry::default().save(root.path()).unwrap();
    assert!(root.path().join("packages/packages.toml").is_file());
    assert_eq!(
        fs::read_to_string(root.path().join("packages.toml")).unwrap(),
        "obsolete root catalogue"
    );
}
#[test]
fn latest_uses_numeric_order_and_resolves_to_an_exact_version() {
    let root = tempfile::tempdir().unwrap();
    let mut registry = Registry { packages: vec![] };
    let req: Requirement = toml::from_str("Name='lib'\nVersion='Latest'\nType='Source'").unwrap();
    let resolve = |registry: &Registry| {
        registry.resolve(
            root.path(),
            std::slice::from_ref(&req),
            BuildMode::Debug,
            "host",
        )
    };
    assert!(resolve(&registry).is_err());
    for version in ["1.10.0", "1.9.9"] {
        registry
            .packages
            .push(toml::from_str(&format!("Name='lib'\nVersion='{version}'\n[Source]")).unwrap());
        fs::create_dir_all(
            root.path()
                .join("packages/lib")
                .join(version)
                .join("source"),
        )
        .unwrap();
    }
    assert_eq!(resolve(&registry).unwrap()[0].requirement.version, "1.10.0");
}

#[test]
fn default_requirement_selects_package_and_rejects_linkage_overrides() {
    let req: Requirement = toml::from_str("Name='demo'\nVersion='1.5.1'").unwrap();
    assert_eq!(req.kind, PackageType::Package);
    assert!(!toml::to_string(&req).unwrap().contains("Type"));
    assert!(
        toml::from_str::<Requirement>(
            "Name='demo'\nVersion='1.5.1'\nType='Source'\nLinkType='Shared'"
        )
        .is_err()
    );
    assert!(version("1.0").is_err());
    assert!(component("../escape").is_err());
    assert!(relative(Path::new("root"), Path::new("../outside")).is_err());
}
#[test]
fn rejects_empty_profiles_and_dependency_cycles() {
    let mut registry: Registry =
        toml::from_str("[[Packages]]\nName='a'\nVersion='1.0.0'\n[Packages.Debug]").unwrap();
    assert!(registry.validate().is_err());
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("packages/a/1.0.0/source");
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("main.mml"), "").unwrap();
    let requirement = Requirement {
        name: "a".into(),
        version: "1.0.0".into(),
        kind: PackageType::Source,
    };
    registry.packages[0].debug = None;
    registry.packages[0].source = Some(Source {
        triplet: None,
        declaration_only: false,
    });
    registry.packages[0].requires.push(requirement.clone());
    assert!(
        registry
            .resolve(
                root.path(),
                &[requirement],
                BuildMode::Default,
                "x86_64-pc-windows-msvc"
            )
            .unwrap_err()
            .contains("cycle")
    );
}

const MIXED: &str = r#"
[[Packages]]
Name = "base"
Version = "1.2.0"
[Packages.Source]

[[Packages]]
Name = "net"
Version = "2.0.0"
Public = ["net::http", "net::socket"]
Requires = [{Name="base", Version="Latest", Type="Source"}]
[Packages.Source]
[[Packages.Debug.Targets]]
Name = "http"
Type = "Static"
Triplet = "host"
Library = "a.lib"
[[Packages.Debug.Targets]]
Name = "dns"
Type = "Static"
Triplet = "host"
Library = "b.lib"
[[Packages.Debug.Targets]]
Name = "socket"
Type = "Shared"
Triplet = "host"
Library = "socket.lib"
Runtime = "socket.dll"
"#;

fn network(kind: PackageType) -> Requirement {
    Requirement {
        name: "net".into(),
        version: "Latest".into(),
        kind,
    }
}

fn create_mixed(root: &Path) -> Registry {
    let catalog: Registry = toml::from_str(MIXED).unwrap();
    catalog.save(root).unwrap();
    fs::create_dir_all(root.join("packages/base/1.2.0/source")).unwrap();
    let net = root.join("packages/net/2.0.0");
    fs::create_dir_all(net.join("source")).unwrap();
    for (name, file) in [
        ("http", "a.lib"),
        ("dns", "b.lib"),
        ("socket", "socket.lib"),
    ] {
        let target = net.join("debug").join(name);
        fs::create_dir_all(target.join("modules")).unwrap();
        fs::write(target.join(file), []).unwrap();
    }
    fs::write(net.join("debug/socket/socket.dll"), []).unwrap();
    let loaded = Registry::load(root).unwrap();
    assert_eq!(loaded, catalog);
    loaded
}

#[test]
fn default_expands_dependency_then_source_and_all_targets_once() {
    let root = tempfile::tempdir().unwrap();
    let registry = create_mixed(root.path());
    let default = network(PackageType::Package);
    let base = Requirement {
        name: "base".into(),
        version: "1.2.0".into(),
        kind: PackageType::Package,
    };
    let outputs = registry
        .resolve(
            root.path(),
            &[default.clone(), base, default],
            BuildMode::Default,
            "host",
        )
        .unwrap();
    let actual: Vec<_> = outputs
        .iter()
        .map(|r| {
            (
                r.requirement.name.as_str(),
                r.target.as_deref(),
                r.requirement.kind,
            )
        })
        .collect();
    assert_eq!(
        actual,
        vec![
            ("base", None, PackageType::Source),
            ("net", None, PackageType::Source),
            ("net", Some("http"), PackageType::Static),
            ("net", Some("dns"), PackageType::Static),
            ("net", Some("socket"), PackageType::Shared)
        ]
    );
    assert!(
        outputs[4]
            .runtime
            .as_ref()
            .unwrap()
            .ends_with("debug/socket/socket.dll")
    );
    assert!(outputs[2].symbols.ends_with("debug/http/modules"));
}

#[test]
fn explicit_requirement_selects_all_targets_of_its_kind() {
    let root = tempfile::tempdir().unwrap();
    let registry = create_mixed(root.path());
    for (kind, expected) in [
        (PackageType::Source, 1),
        (PackageType::Shared, 1),
        (PackageType::Static, 2),
    ] {
        let outputs = registry
            .resolve(root.path(), &[network(kind)], BuildMode::Debug, "host")
            .unwrap();
        assert_eq!(outputs.len(), 1 + expected);
        assert!(outputs[1..].iter().all(|r| r.requirement.kind == kind));
    }
    assert!(
        registry
            .resolve(
                root.path(),
                &[network(PackageType::Package), network(PackageType::Source)],
                BuildMode::Default,
                "host"
            )
            .unwrap_err()
            .contains("Conflicting")
    );
}

#[test]
fn mixed_package_never_silently_loses_a_target() {
    let root = tempfile::tempdir().unwrap();
    let registry = create_mixed(root.path());
    let resolve = |mode, triplet| {
        registry.resolve(root.path(), &[network(PackageType::Package)], mode, triplet)
    };
    assert!(
        resolve(BuildMode::RelWithInfo, "host")
            .unwrap_err()
            .contains("release profile")
    );
    assert!(
        resolve(BuildMode::Default, "other")
            .unwrap_err()
            .contains("does not match")
    );
    fs::remove_file(
        root.path()
            .join("packages/net/2.0.0/debug/socket/socket.dll"),
    )
    .unwrap();
    assert!(
        resolve(BuildMode::Debug, "host")
            .unwrap_err()
            .contains("runtime not found")
    );
}

#[test]
fn validate_installed_targets_before_resolving_them() {
    for (from, to) in [
        ("\"dns\"", "\"http\""),
        ("\"dns\"", "\"../bad\""),
        ("\"Static\"", "\"Source\""),
        ("\"a.lib\"", "\"../a.lib\""),
        ("Runtime = \"socket.dll\"", ""),
    ] {
        let registry: Registry = toml::from_str(&MIXED.replace(from, to)).unwrap();
        assert!(registry.validate().is_err(), "{from} -> {to}");
    }
    assert!(toml::from_str::<Registry>(&format!("{MIXED}\nTypo = true\n")).is_err());
}

#[test]
fn profiles_must_publish_the_same_named_target_kinds() {
    let mut registry: Registry = toml::from_str(MIXED).unwrap();
    let net = &mut registry.packages[1];
    let mut release = net.debug.clone().unwrap();
    release.targets.reverse();
    net.release = Some(release);
    registry.validate().unwrap();
    registry.packages[1].release.as_mut().unwrap().targets.pop();
    assert!(registry.validate().unwrap_err().contains("same targets"));
}

#[test]
fn source_requires_drivers_on_the_host_but_binaries_do_not() {
    let root = tempfile::tempdir().unwrap();
    let mut registry = create_mixed(root.path());
    let library = PathBuf::from("host-library");
    let symbols = library.with_extension(mlc_manifest::SYMBOL_EXTENSION);
    let driver_dir = root.path().join("packages/gen/1.0.0/release/gen");
    fs::create_dir_all(&driver_dir).unwrap();
    fs::write(driver_dir.join(&library), []).unwrap();
    fs::write(driver_dir.join(&symbols), []).unwrap();
    registry.packages.push(Package {
        name: "gen".into(),
        version: "1.0.0".into(),
        public: vec![],
        requires: vec![],
        source: None,
        debug: None,
        release: Some(Variants {
            targets: vec![InstalledTarget {
                name: "gen".into(),
                kind: PackageType::Driver,
                binary: Binary {
                    library,
                    symbols,
                    runtime: None,
                    triplet: crate::paths::HOST_TRIPLET.into(),
                },
            }],
        }),
    });
    registry.packages[1].requires.push(Requirement {
        name: "gen".into(),
        version: "Latest".into(),
        kind: PackageType::Driver,
    });
    registry.validate().unwrap();
    let resolve = |kind| {
        registry
            .resolve(root.path(), &[network(kind)], BuildMode::Debug, "host")
            .unwrap()
    };
    let outputs = resolve(PackageType::Package);
    assert_eq!(outputs[1].requirement.kind, PackageType::Driver);
    assert_eq!(outputs[1].profile, BuildMode::Release);
    assert!(
        resolve(PackageType::Shared)
            .iter()
            .all(|r| r.requirement.kind != PackageType::Driver)
    );
}
