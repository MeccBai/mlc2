mod support;
use std::{fs, process::Command};
fn check(source: &str, error: Option<&str>) {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    fs::write(root.join("config.toml"), "").unwrap();
    fs::write(root.join("main.mml"), source).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root)
        .env("MLC", support::library())
        .args(["build", "main.mml", "--config", "config.toml"])
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&out.stderr);
    assert!(
        match error {
            Some(s) => !out.status.success() && log.contains(s),
            None => out.status.success(),
        },
        "{source}\n{log}"
    );
}
const BAD: &str = "return lifetime contract";
#[test]
fn contracts() {
    check(
        "func wrong(a:'$i32)->$i32{return a;}func main()->i32{val a=1;return $wrong(@a);}",
        Some(BAD),
    );
    let callable = "unit Pick{pub value:i32;} #[operator(Call)]# pub Pick::func get('$self,extra:$i32)->'$i32{return @self->value;}";
    for (changed, error) in [("f.value", Some("Access conflicts")), ("other", None)] {
        check(
            &format!(
                "{callable}func main()->i32{{var f=Pick{{0}};var other=1;val p=f(@other);{changed}=2;return $p;}}"
            ),
            error,
        );
    }
    let pick = "func first(a:'$i32,b:$i32)->'$i32{return a;}";
    for (arg, error) in [("a", Some("Access conflicts")), ("b", None)] {
        check(
            &format!(
                "{pick}func main()->i32{{var a=1;var b=2;val p:func('$i32,$i32)->'$i32=function_get(first);val z=function_call(p,@a,@b);{arg}=0;return $z;}}"
            ),
            error,
        );
    }
    for (field, error) in [("left", None), ("right", Some(BAD))] {
        check(
            &format!(
                "unit Duo<A,B>{{pub right:B;pub left:A;}}func select(d:Duo<'$i32,$i32>)->'$i32{{return d.{field};}}func main()->i32{{val a=1;val b=2;return $select(Duo<$i32,$i32>{{@b,@a}});}}"
            ),
            error,
        );
    }
    check(
        "func inner(a:$'$i32)->'$i32{return $a;}func main()->i32{val n=1;val p=@n;return $inner(@p);}",
        None,
    );
    check(
        "func inner(a:'$$i32)->'$i32{return $a;}func main()->i32{val n=1;val p=@n;return $inner(@p);}",
        Some(BAD),
    );

    check(
        "func inner(a:$$'$i32)->'$i32{return $$a;}func main()->i32{val n=1;val p=@n;val q=@p;return $inner(@q);}",
        None,
    );
    check(
        "func inner(a:$'$$i32)->'$i32{return $$a;}func main()->i32{val n=1;val p=@n;val q=@p;return $inner(@q);}",
        Some(BAD),
    );
    check(
        "unit Pair<A,B>{pub one:A;pub two:B;}func pair(a:'$i32)->Pair<'$i32,$i32>{return Pair<$i32,$i32>{a,a};}func main()->i32{val a=1;return $pair(@a).one;}",
        Some(BAD),
    );
    check(
        "func id(a:$i32)->$i32{return a;}func main()->i32{val f:func('$i32)->'$i32=function_get(id);val n=3;return $function_call(f,@n);}",
        None,
    );
    check(
        "unit Value{pub data:i32;}pub Value::func read('$self,b:$i32)->'$i32{return @self->data;}func main()->i32{val a=Value{0};var b=1;val p=a.read(@b);b=2;return $p;}",
        None,
    );
    check(
        "func wrong(a:'$$i32)->$'$i32{return a;}func main()->i32{val x=1;val p=@x;return $$wrong(@p);}",
        Some(BAD),
    );
}
