#![cfg(windows)]
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
fn invoke(root: &Path, installation: &Path, args: &[&str]) -> Output {
    fs::write(root.join("config.toml"), "").unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_mlc"));
    command
        .current_dir(root)
        .env("MLC", installation)
        .args(args)
        .args(["--config", "config.toml"]);
    if !args.contains(&"--archiver") {
        command.args(["--archiver", "llvm-ar"]);
    }
    command.output().unwrap()
}
fn success(output: Output) {
    assert!(output.status.success(), "{output:?}");
}
fn package(root: &Path, name: &str, version: &str, kind: &str, public: &str) {
    let contents = if kind == "source" {
        "Source='.'".to_owned()
    } else {
        format!("Targets=['{name}']\n[[Project.Targets]]\nName='{name}'\nType='{kind}'")
    };
    fs::write(root.join("Project.toml"),format!("[Project]\nName='test'\nVersion='{version}'\n[[Project.Packages]]\nName='{name}'\nPublic={public}\n{contents}\n")).unwrap();
}
#[test]
fn exported_dispatch_rows_link_from_static_and_shared_packages() {
    let library = tempfile::tempdir().unwrap();
    let consumer = tempfile::tempdir().unwrap();
    fs::create_dir(library.path().join("vdpkg")).unwrap();
    fs::write(
        library.path().join("vdpkg/values.mml"),
        r#"import std::meta;
export generic Able(T) = interface T {func get($self)->i32; func set($mut self,n:i32);}
export unit A {pub x:i32;}
impl A {
    pub func get($self)->i32{return self->x;}
    pub func set($mut self,n:i32){self->x=n;}
}
export unit B {pub x:i32;}
func offset()->i32{return 1;}
global val delta=offset();
impl B {
    pub func get($self)->i32{return self->x+delta;}
    pub func set($mut self,n:i32){self->x=n;}
}
export global const Table=std::meta::VTable(Able,A,B);"#,
    )
    .unwrap();
    fs::write(
        consumer.path().join("main.mml"),
        r#"import std::meta;
import vdpkg::values;
func main()->i32{
    var a=vdpkg::values::A{20};
    var b=vdpkg::values::B{0};
    var p=std::meta::VPtr(vdpkg::values::Table,@a);
    var q=std::meta::VMutPtr(vdpkg::values::Table,@mut b);
    q->set(21);
    return p->get()+q->get();
}"#,
    )
    .unwrap();

    for kind in ["shared", "static"] {
        let installation = tempfile::tempdir().unwrap();
        package(library.path(), "vdpkg", "1.5.1", kind, "['vdpkg::values']");
        success(invoke(
            library.path(),
            installation.path(),
            &["install", "vdpkg", "--release"],
        ));
        fs::write(
            consumer.path().join("Project.toml"),
            format!(
                r#"[Project]
Name='consumer'
Version='1.0.0'
OutputDir='build'
[[Project.Targets]]
Name='app'
Entry='main.mml'
Type='bin'
[[Project.Targets.Requires]]
Name='vdpkg'
Version='1.5.1'
Type='{kind}'
"#
            ),
        )
        .unwrap();
        let result = invoke(
            consumer.path(),
            installation.path(),
            &["run", "app", "--release"],
        );
        assert_eq!(result.status.code(), Some(42), "{kind}: {result:?}");
    }
}

#[test]
fn install_and_consume_all_representations() {
    let library = tempfile::tempdir().unwrap();
    let consumer = tempfile::tempdir().unwrap();
    fs::create_dir_all(library.path().join("test_lib")).unwrap();
    fs::write(library.path().join("test_lib/values.mml"),"import test_lib::helper; export func value()->i32 { return test_lib::helper::number(); } export func<T> identity(value:T)->T { return value; }").unwrap();
    fs::write(
        library.path().join("test_lib/extra.mml"),
        "export func extra()->i32 { return 1; }",
    )
    .unwrap();
    fs::write(
        library.path().join("test_lib/helper.mml"),
        "export func number()->i32 { return 37; }",
    )
    .unwrap();
    fs::write(
        consumer.path().join("main.mml"),
        "import test_lib::values; import test_lib::extra; func main()->i32 { return test_lib::values::identity(test_lib::values::value()) + test_lib::extra::extra(); }",
    )
    .unwrap();
    for kind in ["Source", "Static", "Shared"] {
        let installation = tempfile::tempdir().unwrap();
        package(
            library.path(),
            "test_lib",
            "1.5.1",
            &kind.to_lowercase(),
            "['test_lib::values','test_lib::extra']",
        );
        let installed = invoke(
            library.path(),
            installation.path(),
            &["install", "test_lib", "--json"],
        );
        assert!(installed.status.success(), "{installed:?}");
        let json: serde_json::Value = serde_json::from_slice(&installed.stdout).unwrap();
        assert_eq!(json["command"], "install");
        assert_eq!(json["artifacts"].as_array().unwrap().len(), 1);
        assert_eq!(json["artifacts"][0]["kind"], "package");
        if kind == "Source" {
            assert!(
                installation
                    .path()
                    .join("packages/test_lib/1.5.1/source/test_lib/values.mml")
                    .is_file()
            );
        }
        assert!(installation.path().join("packages/packages.toml").is_file());
        fs::write(consumer.path().join("Project.toml"),format!("[Project]\nName='consumer'\nVersion='1.0.0'\nOutputDir='build'\n[[Project.Targets]]\nName='app'\nEntry='main.mml'\nType='bin'\n[[Project.Targets.Requires]]\nName='test_lib'\nVersion='1.5.1'\nType='{kind}'\n")).unwrap();
        let main = consumer.path().join("main.mml");
        let valid = fs::read_to_string(&main).unwrap();
        fs::write(&main, "import test_lib::helper; func main(){}").unwrap();
        let rejected = invoke(consumer.path(), installation.path(), &["build", "app"]);
        assert!(!rejected.status.success());
        assert!(
            String::from_utf8_lossy(&rejected.stderr)
                .contains("Cannot import non-public library module: test_lib::helper"),
            "{rejected:?}"
        );
        fs::write(&main, valid).unwrap();
        let result = invoke(consumer.path(), installation.path(), &["run", "app"]);
        assert_eq!(result.status.code(), Some(38), "{kind}: {result:?}");
    }
}
#[test]
fn failed_build_does_not_publish() {
    let installation = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("Project.toml"),"[Project]\nName='bad'\nVersion='1.0.0'\nOutputDir='build'\n[[Project.Targets]]\nName='bad'\nType='lib'\n[[Project.Packages]]\nName='bad'\nTargets=['bad']\n").unwrap();
    fs::write(root.path().join("bad.mml"), "pub func broken( {").unwrap();
    assert!(
        !invoke(root.path(), installation.path(), &["install", "bad"])
            .status
            .success()
    );
    assert!(!installation.path().join("packages/packages.toml").exists());
    assert!(
        !installation
            .path()
            .join("packages/bad/1.0.0/source")
            .exists()
    );
}

#[test]
fn transitive_dependencies_and_profiles() {
    let installation = tempfile::tempdir().unwrap();
    let base = tempfile::tempdir().unwrap();
    let wrapper = tempfile::tempdir().unwrap();
    let consumer = tempfile::tempdir().unwrap();
    fn project(root: &Path, name: &str, kind: &str, requires: &str) {
        let entry = match kind {
            "bin" => format!("[[Project.Targets]]\nName='{name}'\nType='bin'\nEntry='main.mml'"),
            "source" => format!("[[Project.Packages]]\nName='{name}'\nSource='.'"),
            _ => format!(
                "[[Project.Targets]]\nName='{name}'\nType='{kind}'\n[[Project.Packages]]\nName='{name}'\nTargets=['{name}']"
            ),
        };
        fs::write(
            root.join("Project.toml"),
            format!(
                "[Project]\nName='{name}'\nVersion='1.0.0'\nOutputDir='build'\n{entry}\n{requires}"
            ),
        )
        .unwrap();
    }
    fn requirement(name: &str, kind: &str) -> String {
        format!("Requires=[{{Name='{name}',Version='1.0.0',Type='{kind}'}}]\n")
    }
    project(base.path(), "base_lib", "lib", "");
    fs::write(
        base.path().join("base_lib.mml"),
        "export func value()->i32 { return 41; }",
    )
    .unwrap();
    project(
        wrapper.path(),
        "wrapper",
        "source",
        &requirement("base_lib", "Static"),
    );
    fs::write(
        wrapper.path().join("wrapper.mml"),
        "import base_lib; export func value()->i32 { return base_lib::value()+1; }",
    )
    .unwrap();
    project(
        consumer.path(),
        "app",
        "bin",
        &requirement("wrapper", "Source"),
    );
    fs::write(
        consumer.path().join("main.mml"),
        "import wrapper; func main()->i32 { return wrapper::value(); }",
    )
    .unwrap();
    for mode in ["--release", "--debug"] {
        success(invoke(
            base.path(),
            installation.path(),
            &["install", "base_lib", mode],
        ));
        if !installation
            .path()
            .join("packages/wrapper/1.0.0/source")
            .exists()
        {
            success(invoke(
                wrapper.path(),
                installation.path(),
                &["install", "wrapper", mode],
            ));
        }
        let result = invoke(consumer.path(), installation.path(), &["run", "app", mode]);
        assert_eq!(result.status.code(), Some(42), "{result:?}");
    }
    // A transitive dependency is available to its owner, but cannot be imported by the application.
    fs::write(
        consumer.path().join("main.mml"),
        "import base_lib; func main()->i32 { return base_lib::value(); }",
    )
    .unwrap();
    let result = invoke(consumer.path(), installation.path(), &["build", "app"]);
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("not a direct dependency"),
        "{result:?}"
    );
}

#[test]
fn declaration_only_source_never_creates_an_archive_or_requires_an_archiver() {
    let installation = tempfile::tempdir().unwrap();
    let source = installation
        .path()
        .join("packages/c_std")
        .join(env!("CARGO_PKG_VERSION"))
        .join("source");
    fs::create_dir_all(source.join("c_std")).unwrap();
    fs::write(
        installation.path().join("packages/packages.toml"),
        format!(
            "[[Packages]]\nName='c_std'\nVersion='{}'\nPublic=['*']\n[Packages.Source]\nDeclarationOnly=true\n",
            env!("CARGO_PKG_VERSION")
        ),
    )
    .unwrap();
    fs::write(source.join("c_std/lib.h"), "int32_t abs(int32_t value);").unwrap();
    success(invoke(
        installation.path(),
        installation.path(),
        &["setup", "--archiver", "missing-archiver"],
    ));
    let consumer = tempfile::tempdir().unwrap();
    fs::write(consumer.path().join("Project.toml"),format!("[Project]\nName='app'\nVersion='1.0.0'\nOutputDir='build'\n[[Project.Targets]]\nName='app'\nEntry='main.mml'\nType='bin'\n[[Project.Targets.Requires]]\nName='c_std'\nVersion='{}'\nType='Source'\n",env!("CARGO_PKG_VERSION"))).unwrap();
    fs::write(
        consumer.path().join("main.mml"),
        "import c_std::lib;#[unsafe]# func main()->i32{return c_std::lib::abs(-9);}",
    )
    .unwrap();
    let result = invoke(
        consumer.path(),
        installation.path(),
        &["run", "app", "--archiver", "missing-archiver"],
    );
    assert_eq!(result.status.code(), Some(9), "{result:?}");
    fn assert_no_archive(root: &Path) {
        for entry in fs::read_dir(root).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                assert_no_archive(&path);
            } else {
                assert_ne!(path.file_name().unwrap(), "c_std.lib");
            }
        }
    }
    assert_no_archive(installation.path());
    assert!(!source.join("c_std.mml").exists());

    let declaration = source
        .join(".compiled/declarations")
        .join(mlc_manifest::Target::default().triplet())
        .join("c_std/lib.sym");
    fs::write(&declaration, b"damaged").unwrap();
    let result = invoke(
        consumer.path(),
        installation.path(),
        &["build", "app", "--archiver", "missing-archiver"],
    );
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        !result.status.success() && stderr.contains("mlc setup"),
        "{result:?}"
    );
    assert!(stderr.contains("lib.sym"), "{stderr}");
    assert_eq!(fs::read(declaration).unwrap(), b"damaged");
}

#[test]
fn specialization_survives_package_declarations() {
    let library = tempfile::tempdir().unwrap();
    let consumer = tempfile::tempdir().unwrap();
    fs::create_dir(library.path().join("sorting")).unwrap();
    fs::write(
        library.path().join("sorting/base.mml"),
        r#"
export enum Mode(i32){Fast(0)}
export unit<T,const M:Mode> Boxed;
export func<const M:Mode> offset()->i32;
"#,
    )
    .unwrap();
    fs::write(
        library.path().join("sorting/fast.mml"),
        r#"
import sorting::base;
using _ = sorting::base::Mode;
export unit<T,Mode::Fast> Boxed {pub data:T;}
impl Boxed<T,Mode::Fast> {
    api func read($self)->T{return self->data;}
}
export func<Mode::Fast> offset()->i32{return 2;}
"#,
    )
    .unwrap();
    fs::write(
        consumer.path().join("main.mml"),
        r#"
import sorting::base;
import sorting::fast;
using _ = {sorting::base::Mode,sorting::base::Boxed,sorting::base::offset}
func main()->i32{
    val b=Boxed<i32,Mode::Fast>{40};
    return b.read()+offset<Mode::Fast>();
}
"#,
    )
    .unwrap();
    for kind in ["static", "shared"] {
        let installation = tempfile::tempdir().unwrap();
        package(
            library.path(),
            "sorting",
            "1.0.0",
            kind,
            "['sorting::base','sorting::fast']",
        );
        success(invoke(
            library.path(),
            installation.path(),
            &["install", "sorting", "--release"],
        ));
        fs::write(
            consumer.path().join("Project.toml"),
            format!(
                r#"[Project]
Name='consumer'
Version='1.0.0'
OutputDir='build'
[[Project.Targets]]
Name='app'
Entry='main.mml'
Type='bin'
[[Project.Targets.Requires]]
Name='sorting'
Version='1.0.0'
Type='{kind}'
"#
            ),
        )
        .unwrap();
        for _ in 0..2 {
            let result = invoke(
                consumer.path(),
                installation.path(),
                &["run", "app", "--release"],
            );
            assert_eq!(result.status.code(), Some(42), "{kind}: {result:?}");
        }
    }
}
