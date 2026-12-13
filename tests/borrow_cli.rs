mod support;

use std::{fs, process::Command};

fn compile(body: &str, expected_error: Option<&str>) {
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
