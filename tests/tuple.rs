mod support;
use std::{fs, process::Command};

fn check(source: &str, error: Option<&str>) {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("main.mml"), source).unwrap();
    fs::write(root.path().join("config.toml"), "").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root.path())
        .env("MLC", support::library())
        .args(["build", "main.mml", "--config", "config.toml"])
        .output()
        .unwrap();
    if let Some(message) = error {
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success()
                && stderr.contains(message)
                && !stderr.contains("internal compiler error"),
            "{stderr}"
        );
        return;
    }
    assert!(out.status.success(), "{out:?}");
    let status = Command::new(
        root.path()
            .join("build/default/main")
            .with_extension(std::env::consts::EXE_EXTENSION),
    )
    .status()
    .unwrap();
    assert!(status.success(), "{status}");
}

#[test]
fn tuple_forms() {
    check(include_str!("../crates/examples/sources/macros.mml"), None);
    check(
        r#"import std::meta;
import std::mem;
func consume(x:res $mut i32, y:i32)->i32{return $x+y;}
#[unsafe]#
func main()->i32 {
    var owner:res=std::mem::alloc<i32>(1);
    $owner=40;
    val saved=std::meta::Tuple<res $mut i32,i32>{owner,2};
    return consume(std::meta::Args(saved))-42;
}"#,
        None,
    );
    check(
        r#"
import std;
import std::meta;
using _ = std::meta::Tuple;
func first(t:Tuple<i32,str>)->i32 {return t._0;}
func nothing(n:$mut i32)->Tuple<> { $n+=1; return std::tuple!(); }
func add(x:i32,y:i32)->i32{return x+y;}
unit Sum {}
impl Sum {
    #[operator(Call)]#
    pub func combine($self,x:i32,y:i32)->i32{return x+y;}
}
func make(n:$mut i32)->Tuple<i32,i32>{
    $n+=1;
    return std::tuple!(3,4);
}
macro func pack!(args:std::meta::Args)->Tuple<args.types>{
    return Tuple(args);
}
func main()->i32 {
    var t=Tuple<i32,str>{10,"abc"};
    t._0=12;
    val a=std::tuple!(30,"abc");
    val b=Tuple{true,2};
    val empty:Tuple<> =std::tuple!();
    val triple=Tuple{1,2,3};
    if triple._2 != 3 {return 10;}
    val pair=std::tuple!(1,2);
    val ptr=function_get(add);
    if ptr(std::meta::Args(pair)) != 3 {return 11;}
    val sum=Sum{};
    if add(std::meta::Args(pair)) != 3 {return 1;}
    if sum(std::meta::Args(pair)) != 3 {return 2;}
    val again=pack!(std::meta::Args(pair));
    if again._1 != 2 {return 3;}
    var n=0;
    if add(std::meta::Args(make(@mut n))) != 7 {return 4;}
    if n != 1 {return 5;}
    if add(2,std::meta::Args(nothing(@mut n)),3) != 5 {return 6;}
    if n != 2 {return 7;}
    val r=std::tuple!(@n,3);
    if $r._0 != 2 {return 8;}
    val q=pack!(std::meta::Args(make(@mut n)));
    if n != 3 || q._1 != 4 {return 12;}
    val nested=std::tuple!(pair,1);
    if nested._0._1 != 2 {return 9;}
    return first(t)+first(a)-b._1-40;
}
"#,
        None,
    );
    check(
        r#"import std;
func main()->i32 {val pair=std::tuple!(42,true);return pair._0-42;}"#,
        None,
    );
    check(
        r#"import std::meta;
func sink(x:i32) {}
func main()->i32 {sink(std::meta::Args(10));return 0;}"#,
        Some("std::meta::Args"),
    );
    check(
        r#"import std::meta;
func main()->i32 {val t=std::meta::Tuple(1,2);return 0;}"#,
        Some("std::meta::Tuple"),
    );
}

#[test]
fn macro_args_require_explicit_type_projection() {
    check(
        r#"import std::meta;
using _ = std::meta::Tuple;
macro func save!(xs:std::meta::Args)->Tuple<xs.types>{
    val saved:Tuple<xs.types> = Tuple(xs);
    return saved;
}
macro func count!(xs:std::meta::Args)->u64 {return xs.types.count;}
func main()->i32 {
    val empty:Tuple<> = save!();
    val pair:Tuple<i32,bool> = save!(42,true);
    if count!() != 0 || count!(42,true) != 2 {return 1;}
    if !pair._1 {return 2;}
    return pair._0-42;
}"#,
        None,
    );
    check(
        r#"import std::meta;
macro func bad!(xs:std::meta::Args)->std::meta::Tuple<xs>{return std::meta::Tuple(xs);}
func main(){val x=bad!(1);}"#,
        Some("xs.types"),
    );
    check(
        r#"import std::meta;
unit<T:std::meta::Types> Bag {}
macro func bad!(items:std::meta::Args)->Bag<items>{return Bag{};}
func main(){val x=bad!(1);}"#,
        Some("items.types"),
    );
}

#[test]
fn resource_spreads_follow_the_receivers_ownership() {
    let shared = "Cannot move a resource through a shared reference";
    let source = r#"import std;
global val closed_count: i32 = 0;
resource Token: i32 {
    null = -1;
    deconstruct = close_token(self);
}
func close_token(fd: i32) {
    std::println!("closed={}", fd);
}
func main() -> i32 {
    val tok: res<Token> = 7;
    val tl = std::lambda(
        (t: res<Token>, flag: bool) -> i32 {
            if flag {
                return 1;
            }
            return 2;
        },
        tok
    );
    return tl(true) - 1;
}"#;
    check(source, Some(shared));
    check(
        &source
            .replace("std::lambda(", "std::lambda_mut(")
            .replace("val tl", "var tl"),
        None,
    );
    check(&source.replace("std::lambda(", "std::lambda_once("), None);
    for arg in ["p->_0", "std::meta::Args($p)"] {
        let direct = format!(
            r#"import std::meta;
resource Token:i32 {{ null = -1; deconstruct = close_token(self); }}
func close_token(fd:i32) {{}}
func take(t:res<Token>) {{}}
func consume(p:$std::meta::Tuple<res<Token>>) {{ take({arg}); }}
func main()->i32 {{return 0;}}"#
        );
        check(&direct, Some(shared));
        check(&direct.replace("p:$", "p:$mut "), None);
    }
}

#[test]
fn nested_lambda_accepts_copyable_capture() {
    check(
        r#"import std;
import std::meta;
func main() -> i32 {
    val inner = std::lambda(
        (base:i32, x:i32) -> i32 {return base+x;},
        10
    );
    val outer = std::lambda(
        (f:std::Lambda<func(i32,i32)->i32, std::meta::Tuple<i32>>, x:i32) -> i32 {
            return f(x)*2;
        },
        inner
    );
    return outer(5) - 30;
}"#,
        None,
    );
}

#[test]
fn instance_diagnostic_lambda_capture() {
    let source = r#"import std;
resource Token:i32 {null=-1;deconstruct=close(self);}
func close(n:i32){}
func main()->i32{
    val t:res<Token> = 7;
    val f=std::lambda((x:res<Token>,flag:bool)->i32{return 1;},t);
    return f(true) + f(false);
}"#;
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("main.mml"), source).unwrap();
    fs::write(root.path().join("config.toml"), "").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root.path())
        .env("MLC", support::library())
        .args(["build", "main.mml", "--config", "config.toml", "--json"])
        .output()
        .unwrap();
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let errors: Vec<_> = doc["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["severity"] == "error")
        .collect();
    assert_eq!(errors.len(), 1, "{doc}");
    let d = errors[0];
    assert!(
        d["message"]
            .as_str()
            .unwrap()
            .contains("Cannot move a resource"),
        "{doc}"
    );
    let snippet = |d: &serde_json::Value| {
        &source[d["span"]["start"].as_u64().unwrap() as usize
            ..d["span"]["end"].as_u64().unwrap() as usize]
    };
    assert_eq!(snippet(d), "f(true)", "{doc}");
    let notes = &d["relatedInformation"];
    assert_eq!(snippet(&notes[0]), "f(false)", "{doc}");
    assert!(
        notes[1]["file"].as_str().unwrap().ends_with("utils.mml"),
        "{doc}"
    );
}

#[test]
fn lambda_signature_errors_keep_the_callers_source() {
    for (args, message) in [
        ("3,5", "Callable argument count mismatch"),
        ("true", "Callable argument 2 type mismatch"),
    ] {
        let source = format!(
            r#"import std;
func main()->i32 {{
    val x=std::lambda((a:i32,b:i32)->i32{{return a+b;}},10);
    return x({args});
}}"#
        );
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("main.mml"), &source).unwrap();
        fs::write(root.path().join("config.toml"), "").unwrap();
        let out = support::run_with_library(
            Command::new(env!("CARGO_BIN_EXE_mlc"))
                .current_dir(root.path())
                .args(["check", "main.mml", "--config", "config.toml", "--json"]),
        );
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let error = &report["diagnostics"][0];
        assert!(
            error["message"].as_str().unwrap().contains(message),
            "{report}"
        );
        assert!(
            error["file"].as_str().unwrap().ends_with("main.mml"),
            "{report}"
        );
        let span = &error["span"];
        assert_eq!(
            &source
                [span["start"].as_u64().unwrap() as usize..span["end"].as_u64().unwrap() as usize],
            format!("x({args})")
        );
        assert!(
            error["relatedInformation"]
                .as_array()
                .is_none_or(Vec::is_empty),
            "{report}"
        );
    }
}
