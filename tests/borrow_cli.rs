mod support;

use std::{fs, process::Command};

// All compiler processes in this binary publish to the same package cache.
static COMPILER_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
fn compile(body: &str, expected_error: Option<&str>) {
    let _guard = COMPILER_LOCK.lock().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    fs::write(root.join("config.toml"), "").unwrap();
    fs::write(
        root.join("main.mml"),
        format!(
            r#"
        import std;
        func main()->i32 {{
            var v=std::Vec<i32>::new();
            v.push(1);
            {body}
        }}
    "#
        ),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root)
        .env("MLC", support::library())
        .args(["build", "main.mml", "--config", "config.toml"])
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&out.stderr);
    if let Some(error) = expected_error {
        assert!(
            !out.status.success() && log.contains(error),
            "{body}: {log}"
        );
    } else {
        assert!(out.status.success(), "{body}: {log}");
        let exe = root
            .join("build/default/main")
            .with_extension(std::env::consts::EXE_EXTENSION);
        assert_eq!(
            Command::new(exe).status().unwrap().code(),
            Some(0),
            "{body}"
        );
    }
}

#[test]
fn live_iterator_blocks_growth_until_last_use() {
    for body in [
        "val it=v.iter(); val p=@it; v.push(2); return $p->get_ref();",
        "val it=v.iter(); v.push(2); return $it.get_ref();",
        "val it=v.iter_mut(); v.push(2); return $it.get_ref();",
        "val it=v.iter(); val p=it.get_ref(); v.push(2); return $p;",
        "val o=v.get(0); v.push(2); return $o.unwrap();",
    ] {
        compile(body, Some("Access conflicts with a live borrow"));
    }
    compile(
        "val it=v.iter(); val a=$it.get_ref(); v.push(2); return a-1;",
        None,
    );
}

#[test]
fn stored_reference_outlives_temporary_wrapper() {
    compile("$v.get_mut(0).unwrap() += 1; return $v[0]-2;", None);
    compile("val p=v.get_mut(0).unwrap(); return $p-1;", None);
    compile(
        "val p=v.get_mut(0).unwrap(); v.push(2); return $p;",
        Some("Access conflicts with a live borrow"),
    );
}

#[test]
fn mutable_iterator_requires_exclusive_access_until_last_use() {
    compile(
        "var it=v.iter_mut(); val p=it.get_mut(); it.to_next(); return $p;",
        Some("Access conflicts with a live borrow"),
    );
    compile(
        "var it=v.iter_mut(); val p=it.get_mut(); val q=it.get_mut(); return $p+$q;",
        Some("Access conflicts with a live borrow"),
    );
    compile(
        "var it=v.iter_mut(); val p=it.get_mut(); $p=2; val q=it.get_mut(); return $q-2;",
        None,
    );
}

#[test]
fn mutable_option_and_loop_match() {
    compile(
        r#"
        for i in std::range(0,2) {
            val x=v.get_mut(0);
            match(p=@x) {
                $mut i32 => { $$p = $$p + 1; },
                _ => {return 9;}
            }
        }
        val value=v.get(0);
        return $value.unwrap()-3;
    "#,
        None,
    );
    compile(
        "var a=1; var p=@a; val q=@mut p; $$q=5; return 0;",
        Some("not writable"),
    );
    compile(
        "val x=v.get(0); match(p=@x){$i32=>{$$p=3;},_=>{}} return 0;",
        Some("not writable"),
    );
}

#[test]
fn union_match_tracks_only_payloads_that_carry_references() {
    compile(
        r#"
        val nested:std::Option<std::Result<i32,str>> = std::Result{42};
        val scalar:std::Result<i32,$i32> = 7;
        return nested.unwrap().unwrap() + scalar.unwrap() - 49;
        "#,
        None,
    );
    compile(
        r#"
        match item = v.get(0) {
            $i32 => { v.push(2); return $item; },
            _ => { return 0; }
        }
        "#,
        Some("Access conflicts with a live borrow"),
    );
}

#[test]
fn nested_argument_reads_and_unwrap() {
    compile(
        r#"
        v.push(cast<i32>(v.len()));
        v.push($v.get(0).unwrap());
        val o = v.get_mut(0);
        $o.unwrap() = 4;
        val r = std::Result<i32,i32>{7};
        return r.unwrap() + $v.get(0).unwrap() - 11;
    "#,
        None,
    );
}

#[test]
fn signature_contract_controls_incremental_and_binary_callers() {
    use mlc_builder::artifacts::{self, ObjectMode};
    let _guard = COMPILER_LOCK.lock().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    fs::write(root.join("config.toml"), "").unwrap();
    let build = |expected: Option<&str>| {
        let out = Command::new(env!("CARGO_BIN_EXE_mlc"))
            .current_dir(root)
            .env("MLC", support::library())
            .args(["build", "main.mml", "--config", "config.toml"])
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.success(), expected.is_none(), "{log}");
        if let Some(text) = expected {
            assert!(log.contains(text), "{log}");
        }
    };
    let leaf = root.join("leaf.mml");
    let source = "export func first(a:'$i32,b:$i32)->'$i32 {return a;}";
    let main =
        "import leaf; func main()->i32 {var a=0;var b=1;val p=leaf::first(@a,@b);b=2;return $p;}";
    let conflict = Some("Access conflicts with a live borrow");
    fs::write(root.join("main.mml"), main).unwrap();
    fs::write(&leaf, source).unwrap();
    build(None);
    // Only the signature changes. Unmarked signatures borrow every input.
    fs::write(&leaf, source.replace("'", "")).unwrap();
    build(conflict);
    fs::write(&leaf, source.replace("return a;", "return b;")).unwrap();
    build(Some("return source contract"));
    fs::write(&leaf, source.replace("->'$i32", "->$i32")).unwrap();
    build(Some("return source contract"));
    let provider_source = format!(
        "{source} export unit Out{{pub value:$i32;}}; export func put(o:$mut Out*,v:$i32'){{o->value=v;}}"
    );
    fs::write(&leaf, provider_source).unwrap();
    build(None);
    let objects = root
        .join("build/objects/default")
        .join(mlc_manifest::Target::default().triplet());
    // Produce a standalone provider rather than copying the binary target's shared CGU.
    let provider = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root)
        .env("MLC", support::library())
        .args([
            "build",
            "leaf.mml",
            "--config",
            "config.toml",
            "--type",
            "static",
            "--archiver",
            "llvm-ar",
        ])
        .output()
        .unwrap();
    assert!(provider.status.success(), "{provider:?}");
    let mut m = artifacts::load(&objects.join("leaf.sym")).unwrap().manifest;
    m.config.object = ObjectMode::Only;
    fs::copy(objects.join("leaf.obj"), root.join("leaf.obj")).unwrap();
    if m.config.ctfe_hash.is_some() {
        fs::copy(objects.join("leaf.ctfe"), root.join("leaf.ctfe")).unwrap();
    }
    fs::write(root.join("leaf.sym"), artifacts::to_binary(&m).unwrap()).unwrap();
    fs::remove_file(leaf).unwrap();
    build(None);
    fs::write(root.join("main.mml"), main.replace("b=2;", "a=2;")).unwrap();
    build(conflict);
    fs::write(root.join("main.mml"), "import leaf;func main()->i32{var a=0;var o=leaf::Out{@a};anonymous{var b=1;leaf::put(@mut o,@b);}return $o.value;}").unwrap();
    build(Some("gone out of scope"));
}

#[test]
fn vector_keeps_written_references_live() {
    compile(
        "var refs=std::Vec<$i32>::new();anonymous{var b=2;refs.push(@b);}return $$refs.at(0);",
        Some("gone out of scope"),
    );
}

#[test]
fn default_contract_conservatively_associates_aggregate_outputs() {
    compile_with_aggregate("a");
    compile_with_aggregate("b");
}

fn compile_with_aggregate(changed: &str) {
    let _guard = COMPILER_LOCK.lock().unwrap();
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    fs::write(root.join("config.toml"), "").unwrap();
    fs::write(
        root.join("main.mml"),
        format!(
            r#"
unit Duo {{ pub left:$i32; pub right:$i32; }};
func swap(p:Duo)->Duo {{return Duo{{p.right,p.left}};}}
func main()->i32 {{
    var a=0; var b=1;
    val p=swap(Duo{{@a,@b}}).left;
    {changed}=2;
    return $p;
}}
"#
        ),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root)
        .env("MLC", support::library())
        .args(["build", "main.mml", "--config", "config.toml"])
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && log.contains("Access conflicts with a live borrow"),
        "{log}"
    );
}

#[test]
fn callee_cannot_install_a_short_lived_borrow_in_caller_storage() {
    let _guard = COMPILER_LOCK.lock().unwrap();
    let project = tempfile::tempdir().unwrap();
    fs::write(
        project.path().join("main.mml"),
        r#"
unit Out { pub value:$i32; };
func put(out:$mut Out, v:$i32) {
    out->value = v;
}
func main() -> i32 {
    var a = 1;
    var o = Out{@a};
    anonymous {
        var b = 2;
        put(@mut o, @b);
    }
    return $o.value;
}
"#,
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(project.path())
        .env("MLC", support::library())
        .args(["build", "main.mml"])
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success()
            && log.contains("Cannot write a borrowed reference")
            && log.contains("out->value = v;"),
        "{log}"
    );
}
