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
#[test]
fn nested_output_slots() {
    let inner = "func inner(p:'4 $'5 $i32)->'4 $'5 $i32{return p;}";
    for body in ["p", "inner(p)"] {
        for (slot, error) in [("'1 ", None), ("'2 ", Some(BAD)), ("", Some(BAD))] {
            check(
                &format!(
                    "{inner}func relay(p:'0 $'1 $i32,n:'2 $i32)->'0 ${slot}$i32{{return {body};}}func main()->i32{{val n=1;val p=@n;return $$relay(@p,@n);}}"
                ),
                error,
            );
        }
    }
}
const BAD: &str = "return source contract";
#[test]
fn contracts() {
    check(
        "func wrong(a:'$i32)->$i32{return a;}func main()->i32{val a=1;return $wrong(@a);}",
        Some(BAD),
    );
    let callable = "unit Pick{pub value:i32;} impl Pick { #[operator(Call)]# pub func get('$self,extra:$i32)->'$i32{return @self->value;} }";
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
    for (field, error) in [("left", None), ("right", None)] {
        check(
            &format!(
                "unit Duo<A,B>{{pub right:B;pub left:A;}}func select(d:'8 Duo<$i32,$i32>)->'8 $i32{{return d.{field};}}func main()->i32{{val a=1;val b=2;return $select(Duo<$i32,$i32>{{@b,@a}});}}"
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
        "unit Pair<A,B>{pub one:A;pub two:B;}func pair(a:'$i32)->'Pair<$i32,$i32>{return Pair<$i32,$i32>{a,a};}func main()->i32{val a=1;return $pair(@a).one;}",
        None,
    );
    check(
        "func id(a:$i32)->$i32{return a;}func main()->i32{val f:func('$i32)->'$i32=function_get(id);val n=3;return $function_call(f,@n);}",
        None,
    );
    check(
        "unit Value{pub data:i32;}impl Value { pub func read('$self,b:$i32)->'$i32{return @self->data;} }func main()->i32{val a=Value{0};var b=1;val p=a.read(@b);b=2;return $p;}",
        None,
    );
    check(
        "func wrong(a:'$$i32)->$'$i32{return a;}func main()->i32{val x=1;val p=@x;return $$wrong(@p);}",
        Some(BAD),
    );
}
#[test]
fn numbered_slots() {
    let pick = "func pick(a:'7 $i32,b:'3 $i32)->'7 $i32{return a;}";
    for (changed, error) in [("a", Some("Access conflicts")), ("b", None)] {
        check(
            &format!(
                "{pick}func main()->i32{{var a=1;var b=2;val f:func('$i32,'1 $i32)->'0 $i32=function_get(pick);val z=f(@a,@b);{changed}=3;return $z;}}"
            ),
            error,
        );
    }
    check(
        &format!(
            "{pick}func main()->i32{{val a=1;val b=2;val f:func('1 $i32,'1 $i32)->'1 $i32=function_get(pick);return $f(@a,@b);}}"
        ),
        None,
    );
    check(
        &format!(
            "{pick}func main()->i32{{val f:func('0 $i32,'1 $i32)->'1 $i32=function_get(pick);return 0;}}"
        ),
        Some("Type mismatch"),
    );
    check(
        "func wrong(a:'0 $i32,b:'1 $i32)->'1 $i32{return a;}func main()->i32{val a=1;return $wrong(@a,@a);}",
        Some(BAD),
    );
    check(
        "func inner(a:'0 $'1 $i32)->'1 $i32{return $a;}func main()->i32{val n=1;val p=@n;return $inner(@p);}",
        None,
    );
    check(
        "func wrong(a:'0 $'1 $i32)->'0 $i32{return $a;}func main()->i32{val n=1;val p=@n;return $wrong(@p);}",
        Some(BAD),
    );
    check(
        "unit View{pub n:i32;}impl View { pub func get('7 $self,n:'9 $i32)->'7 $i32{return @self->n;} }func main()->i32{val v=View{1};var n=2;val r=v.get(@n);n=3;return $r;}",
        None,
    );
}
