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
#[operator(Call)]#
pub Sum::func combine($self,x:i32,y:i32)->i32{return x+y;}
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
