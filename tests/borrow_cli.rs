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
        "val it=v.iter(); val p=@it; v.push(2); return p->get_clone();",
        "val it=v.iter(); v.push(2); return it.get_clone();",
        "val it=v.iter_mut(); v.push(2); return $it.get_ref();",
        "val it=v.iter(); val p=it.get_ref(); v.push(2); return $p;",
        "val o=v.get(0); v.push(2); return $o.unwrap();",
    ] {
        compile(body, Some("Access conflicts with a live borrow"));
    }
    compile(
        "val it=v.iter(); val a=it.get_clone(); v.push(2); return a-1;",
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
fn nested_argument_reads_and_unwrap() {
    compile(
        r#"
        v.push(cast<i32>(v.len()));
        v.push($v.get(0).unwrap());
        val o = v.get_mut(0);
        $o.unwrap() = 4;
        val r = std::Result<i32,i32>{std::Success<i32>{7}};
        return r.unwrap() + $v.get(0).unwrap() - 11;
    "#,
        None,
    );
}

#[test]
fn persisted_return_sources_and_body_only_invalidation() {
    use mlc_builder::artifacts::{self, ObjectMode};
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    fs::write(root.join("config.toml"), "").unwrap();
    let build = |ok: bool| {
        let out = Command::new(env!("CARGO_BIN_EXE_mlc"))
            .current_dir(root)
            .env("MLC", support::library())
            .args(["build", "main.mml", "--config", "config.toml"])
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.success(), ok, "{log}");
        if !ok {
            assert!(log.contains("Access conflicts with a live borrow"), "{log}");
        }
    };
    let leaf = root.join("leaf.mml");
    let source = r#"
export func first(a:$i32,b:$i32)->$i32 {return helper(a,b);}
func helper(a:$i32,b:$i32)->$i32 {return a;}
export func choose(a:$i32,b:$i32,c:bool)->$i32 {if(c){return a;}return b;}
export unit Pair { pub x:$i32; };
export func wrap(a:$i32,b:$i32)->Pair {return Pair{a};}
api Pair::func read(self,b:$i32)->$i32 {return self->x;}
"#;
    fs::write(&leaf, source).unwrap();
    let main =
        "import leaf; func main()->i32 {var a=0;var b=1;val p=leaf::first(@a,@b);b=2;return $p;}";
    fs::write(root.join("main.mml"), main).unwrap();
    build(true);
    let objects = root
        .join("build/objects/default")
        .join(mlc_manifest::Target::default().triplet());
    let mut m = artifacts::load(&objects.join("leaf.sym")).unwrap().manifest;
    let sources = &m.symbols.summary.return_sources;
    for (name, expected) in [
        ("first", vec![0]),
        ("choose", vec![0, 1]),
        ("wrap", vec![0]),
        ("read", vec![0]),
    ] {
        let actual = sources
            .iter()
            .find(|(k, _)| k.ends_with(name))
            .map(|(_, v)| v);
        assert_eq!(actual, Some(&expected), "{sources:?}");
    }
    fs::write(&leaf, source.replacen("return a;", "return b;", 1)).unwrap();
    build(false);
    m.config.object = ObjectMode::Only;
    fs::copy(objects.join("leaf.obj"), root.join("leaf.obj")).unwrap();
    fs::write(root.join("leaf.sym"), artifacts::to_binary(&m).unwrap()).unwrap();
    fs::remove_file(leaf).unwrap();
    build(true);
    fs::write(root.join("main.mml"), main.replace("b=2;", "a=2;")).unwrap();
    build(false);
}
