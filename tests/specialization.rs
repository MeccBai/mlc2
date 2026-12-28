mod support;
use std::{fs, process::Command};

fn check(files: &[(&str, &str)], error: Option<&str>) {
    let dir = tempfile::tempdir().unwrap();
    for (name, src) in files {
        fs::write(dir.path().join(format!("{name}.mml")), src).unwrap();
    }
    fs::write(dir.path().join("config.toml"), "").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(dir.path())
        .env("MLC", support::library())
        .args(["build", "main.mml", "--config", "config.toml"])
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&out.stderr);
    if let Some(msg) = error {
        assert!(
            !out.status.success() && log.contains(msg) && !log.contains("internal compiler error"),
            "{log}"
        );
        return;
    }
    assert!(out.status.success(), "{log}");
    let status = Command::new(
        dir.path()
            .join("build/default/main")
            .with_extension(std::env::consts::EXE_EXTENSION),
    )
    .status()
    .unwrap();
    assert!(status.success(), "{status}");
}

const PRIMARY: &str = r#"
export enum Kind(i32){A(0),B(1)}
export unit<T,const S:Kind> Boxed;
export func<T,const S:Kind> pick(x:T)->T;
"#;
const IMPL: &str = r#"
import base;
using _ = base::Kind;
export unit<T,Kind::A> Boxed {pub data:T;}
impl Boxed<T,Kind::A> {
    api func read($self)->T{return self->data;}
}
export func<T,Kind::A> pick(x:T)->T{return x;}
"#;
#[test]
fn imports() {
    check(
        &[
            ("base", PRIMARY),
            ("a", IMPL),
            ("all", "export import base; export import a;"),
            (
                "main",
                r#"
import all;
func main()->i32{
    val b=base::Boxed<i32,base::Kind::A>{42};
    return base::pick<i32,base::Kind::A>(b.read())-42;
}"#,
            ),
        ],
        None,
    );
}
#[test]
fn boundaries() {
    check(
        &[(
            "main",
            "enum K(i32){A(0),B(0)} unit<const S:K> Foo;unit<K::A> Foo{} unit<K::B> Foo{} func main(){}",
        )],
        Some("Conflicting visible"),
    );
    check(
        &[
            ("base", PRIMARY),
            (
                "main",
                "import base;func main()->i32{return base::pick<i32,base::Kind::B>(42);}",
            ),
        ],
        Some("No visible specialization"),
    );
    check(
        &[(
            "main",
            "enum K(i32){A(0)} enum Q(i32){A(0)} unit<const S:K> F;unit<Q::A> F{} func main(){}",
        )],
        Some("Expected a variant"),
    );
    check(
        &[(
            "main",
            "enum K(i32){A(0)} unit<const S:K,const T:K> F;unit<K::A> F{} func main(){}",
        )],
        Some("Supply every"),
    );
    check(
        &[(
            "main",
            "enum K(i32){A(0)} unit U{} impl U { pub func<K::A> test($self){} } func main(){}",
        )],
        Some("Interfaces cannot"),
    );
}
#[test]
fn empty_body_is_not_primary() {
    check(
        &[(
            "main",
            "enum K(i32){A(0)} func<const S:K> noop(){} func main()->i32{noop<K::A>();return 0;}",
        )],
        None,
    );
}
#[test]
fn local() {
    check(
        &[(
            "main",
            r#"
enum K(i32){A(0),B(1)}
unit<const S:K> Foo;
unit<K::A> Foo { pub x:i32; }
unit<K::B> Foo { pub y:bool; }
impl Foo<K::A> {
    pub func read($self)->i32{return self->x;}
}
func<const S:K,const U:K> pick(x:i32)->i32;
func<K::A,K::B> pick(x:i32)->i32{return x+1;}
func main()->i32{val f=Foo<K::A>{41};val b=Foo<K::B>{true};if b.y{return pick<K::A,K::B>(f.read())-42;}return 1;}
"#,
        )],
        None,
    )
}

#[test]
fn rejected() {
    check(
        &[
            ("base", PRIMARY),
            (
                "main",
                "import base;func main()->i32{val b=base::Boxed<i32,base::Kind::A>{42};return 0;}",
            ),
        ],
        Some("No visible specialization"),
    );
    check(
        &[
            ("base", PRIMARY),
            ("a", IMPL),
            ("b", IMPL),
            ("main", "import a;import b;func main(){}"),
        ],
        Some("Conflicting visible"),
    );
    check(
        &[("main", "unit<const X:i32> Bad;func main(){}")],
        Some("Only enum"),
    );
    check(
        &[(
            "main",
            "enum K(i32){A(0)} unit<const X:K> Bad;impl Bad { pub func f($self){} } func main(){}",
        )],
        Some("Interfaces must belong"),
    );
    check(
        &[(
            "main",
            "enum K(i32){A(0)} func<const S:K> f(x:'$i32)->'$i32;func<K::A> f(x:$i32)->$i32{return x;}func main(){}",
        )],
        Some("lifetime contract"),
    );
}
