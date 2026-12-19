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
api Pair::func read($self,b:$i32)->$i32 {return self->x;}
api Pair::func reborrow($self)->$i32 {return @self->x[0];}
export unit Owned { pub allocation:res $mut i32; pub data:$i32; };
api Owned::func passthrough($self)->$i32 {return self->data;}
api Owned::func borrowed($self)->$i32 {return @self->data[0];}
export func second(a:$i32,b:$i32)->$i32 {return first(b,a);}
export func chain(a:$i32,b:$i32)->$i32 {return second(b,a);}
export func forward(p:$Pair,b:$i32)->$i32 {return p->read(b);}
export func either(p:$Pair,b:$i32,c:bool)->$i32 {if(c){return forward(p,b);}return b;}
export unit Mixed { pub n:i32; pub x:$i32; };
export func both(p:$Mixed,c:bool)->$i32 {if(c){return @p->n;}return p->x;}
export unit Duo { pub left:$i32; pub right:$i32; };
export func swap(p:Duo)->Duo {return Duo{p.right,p.left};}
export func select_right(p:$Duo)->$i32 {return p->right;}
export func at_one(p:[$i32:2])->$i32 {return p[1];}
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
    use mlc_core::ast::linear::{
        ReturnOrigin::{Direct, Stored},
        ReturnSource,
        SourceStep::{Field, Index},
    };
    let stored_field = |i| ReturnSource {
        origin: Stored(0),
        input: vec![Field(i)],
        output: vec![],
    };
    let sources = &m.symbols.summary.return_sources;
    for (name, expected) in [
        ("first", vec![Direct(0).into()]),
        ("choose", vec![Direct(0).into(), Direct(1).into()]),
        (
            "wrap",
            vec![ReturnSource {
                origin: Direct(0),
                input: vec![],
                output: vec![Field(0)],
            }],
        ),
        ("read", vec![stored_field(0)]),
        ("reborrow", vec![Direct(0).into(), stored_field(0)]),
        ("passthrough", vec![stored_field(1)]),
        ("borrowed", vec![Direct(0).into(), stored_field(1)]),
        ("second", vec![Direct(1).into()]),
        ("chain", vec![Direct(0).into()]),
        ("forward", vec![stored_field(0)]),
        ("either", vec![Direct(1).into(), stored_field(0)]),
        ("both", vec![Direct(0).into(), stored_field(1)]),
        ("select_right", vec![stored_field(1)]),
        (
            "swap",
            vec![
                ReturnSource {
                    origin: Direct(0),
                    input: vec![Field(0)],
                    output: vec![Field(1)],
                },
                ReturnSource {
                    origin: Direct(0),
                    input: vec![Field(1)],
                    output: vec![Field(0)],
                },
            ],
        ),
        (
            "at_one",
            vec![ReturnSource {
                origin: Direct(0),
                input: vec![Index(Some(1))],
                output: vec![],
            }],
        ),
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
    for pick in [
        "leaf::swap(pair).left",
        "leaf::select_right(@pair)",
        "leaf::at_one([@a,@b])",
    ] {
        let body = format!(
            "import leaf; func main()->i32 {{var a=0;var b=1;val pair=leaf::Duo{{@a,@b}};val p={pick};a=2;return $p;}}"
        );
        fs::write(root.join("main.mml"), &body).unwrap();
        build(true);
        fs::write(root.join("main.mml"), body.replace("a=2;", "b=2;")).unwrap();
        build(false);
    }
    fs::write(root.join("main.mml"), main.replace("b=2;", "a=2;")).unwrap();
    build(false);
    // No source body is available. Loading the stored reference must retain
    // the actual referent, including across the extra forwarding call.
    let stored = "import leaf; func main()->i32 {var a=0;var b=1;val p=leaf::forward(@leaf::wrap(@a,@b),@b);b=2;return $p;}";
    fs::write(root.join("main.mml"), stored).unwrap();
    build(true);
    fs::write(root.join("main.mml"), stored.replace("b=2;", "a=2;")).unwrap();
    build(false);
    let borrowed = "import leaf; func main()->i32 {var a=0;var b=1;var pair=leaf::wrap(@a,@b);val p=pair.reborrow();pair=leaf::wrap(@b,@a);return $p;}";
    fs::write(root.join("main.mml"), borrowed).unwrap();
    build(false);
    fs::write(
        root.join("main.mml"),
        borrowed.replace("reborrow()", "read(@b)"),
    )
    .unwrap();
    build(true);
}
