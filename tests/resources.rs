#![cfg(windows)]
mod support;
use mlc_builder::llvm::IrCompiler;
use mlc_manifest::Target;
use std::{fs, process::Command};

#[test]
fn resource_errors_are_reported_before_generation() {
    let root = tempfile::tempdir().unwrap();
    let lib = support::library();
    for (body, message) in [
        ("var p = std::mem::alloc<i32>(1);", "explicit res owner"),
        ("var x=1; var q=cast<$i32>(@x);", "Invalid argument or target type"),
        ("var x=1; var q=cast<u64>(@x);", "Invalid argument or target type"),
        ("var q=cast<u64>(function_get(main));", "Invalid argument or target type"),
        ("var p:res=std::mem::alloc<i32>(1); std::mem::unsafe_delete(p);", "Invalid argument or target type"),
        ("var p = @mut 1; var q:res $mut i32 = p;", "assignment"),
    ] {
        fs::write(
            root.path().join("main.mml"),
            format!("import std::mem; #[unsafe]# func main() {{ {body} }}"),
        )
        .unwrap();
        let compile = Command::new(env!("CARGO_BIN_EXE_mlc"))
            .current_dir(root.path())
            .args(["ll", "main.mml"])
            .env("MLC", &lib)
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&compile.stderr);
        assert!(!compile.status.success(), "{body}");
        assert!(error.contains(message), "{error}");
    }
}

#[test]
fn resources_move_return_and_cleanup_run_with_gnu_ucrt() {
    let root = tempfile::tempdir().unwrap();
    let source = r#"
import std::mem;
unit Outer { pub inner:Inner; pub extra:i64; };
unit Inner { pub p:res $mut i32; };
unit Box<T> { pub value:T; };
unit ArrayOwner { pub items:[Inner:2]; };
func consume_outer(value:Outer) {}
func wrap(p:res $mut i32) -> Outer { return Outer{Inner{p},7}; }
func consume_box(value:Box<res $mut i32>) {}
#[unsafe]#
func make() -> res $mut i32 {
    var p:res = std::mem::alloc<i32>(3);
    p[0] = 10;
    p[1] = 20;
    return p;
}

func consume(p:res $mut i32) -> i32 { return p[0]+p[1]; }
#[unsafe]#
func main() -> i32 {
    var array_a:res = std::mem::alloc<i32>(1);
    var array_b:res = std::mem::alloc<i32>(1);
    var array = ArrayOwner{[Inner{array_a},Inner{array_b}]};
    var array_moved:res = array;
    var inner:res = std::mem::alloc<i32>(1);
    var outer = wrap(inner);
    var moved:res = outer;
    consume_outer(moved);
    var boxed:res = std::mem::alloc<i32>(1);
    consume_box(Box<res $mut i32>{boxed});
    var old:res = std::mem::alloc<i32>(1);
    var replaced_unit = Inner{old};
    var fresh:res = std::mem::alloc<i32>(1);
    fresh[0] = 42;
    replaced_unit = Inner{fresh};
    var member:res = replaced_unit.p;
    if (member[0] != 42) { return 2; }
    var a:res $mut i32 = make();
    var b:res = a;
    val sum = consume(b);
    for i in test_range(0, 3) {
        var t:res $mut i32 = std::mem::alloc<i32>(1);
        t[0] = i;
        if (i == 0) { continue; }
        break;
    }
    anonymous {
        var manual:res $mut i32 = std::mem::alloc<i32>(1);
        std::mem::dealloc<i32>(manual);
    }
    var replaced:res $mut i32 = std::mem::alloc<i32>(1);
    replaced = std::mem::alloc<i32>(2);
    var nested:res = std::mem::null_alloc<res $mut i32>(3);
    var element:res = std::mem::alloc<i32>(1);
    element[0] = 42;
    nested[0] = element;
    var other:res = std::mem::alloc<i32>(1);
    nested[2] = other;
    var taken:res = nested[0];
    if (taken[0] != 42) { return 1; }
    std::mem::dealloc<res $mut i32>(nested);
    return sum-30;
}
"#;
    fs::write(
        root.path().join("main.mml"),
        format!("{source}{}", include_str!("fixtures/iterator.mml")),
    )
    .unwrap();
    let lib = support::library();
    let compile = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root.path())
        .args(["ll", "main.mml"])
        .env("MLC", lib)
        .output()
        .unwrap();
    assert!(
        compile.status.success(),
        "{}",
        String::from_utf8_lossy(&compile.stderr)
    );
    let compiler = IrCompiler::init(Target::default().triplet()).unwrap();
    let mut objects = Vec::new();
    for file in fs::read_dir(
        root.path()
            .join("build/ll/default")
            .join(mlc_manifest::Target::default().triplet()),
    )
    .unwrap()
    {
        let path = file.unwrap().path();
        if path.extension().is_some_and(|extension| extension == "ll") {
            let object = path.with_extension("obj");
            let ir = fs::read_to_string(&path)
                .unwrap()
                .replace("@\"free\"", "@\"tracked_free\"")
                .replace("@free(", "@tracked_free(");
            compiler.emit(ir, &object).unwrap();
            objects.push(object);
        }
    }
    let executable = root.path().join("resources.exe");
    objects.push(support::compile_c(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/resources_runtime.c"),
        root.path(),
    ));
    let link = support::link(&objects, &executable);
    assert!(
        link.status.success(),
        "{}",
        String::from_utf8_lossy(&link.stderr)
    );
    let output = Command::new(executable).output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn policy_program(source: &str) -> std::process::Output {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("main.mml"), source).unwrap();
    Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root.path())
        .args(["run", "main.mml"])
        .env("MLC", support::library())
        .output()
        .unwrap()
}

#[test]
fn owned_match_drops_only_the_active_payload_once() {
    let out = policy_program(
        r#"import c_std::io;
resource File:i32 {null=-1;deconstruct=close(self);}
#[unsafe]# func close(fd:i32)->i32{c_std::io::putchar(48+fd);return 0;}
unit Holder{pub file:res<File>;};
union Choice = Holder | bool;
func make(n:i32)->Choice{var h:res<File> = n;return Choice{Holder{h}};}
impl Choice {
    pub func take(self)->Holder{match(p=self){Holder=>{return p;},bool=>{var h:res<File> = -1;return Holder{h};}}}
}
func main()->i32{
    anonymous {var a=make(1);var h=a.take();}
    match(p=make(2)){Holder=>{},bool=>{}}
    match(p=make(3)){_=>{}}
    return 0;
}"#,
    );
    assert!(out.status.success(), "{out:?}");
    assert!(out.stdout.ends_with(b"123"), "{out:?}");
}

#[test]
fn resource_policy_preserves_zero_handle_and_resets_nested_moves() {
    let out = policy_program(
        r#"
import c_std::io;
import std::mem;
resource File: i32 {
    null = -1;
    deconstruct = close(self);
}
#[unsafe]# func close(fd:i32) -> i32 { c_std::io::putchar(48 + fd); return 0; }
unit Holder { pub file:res<File>; };
#[unsafe]#
func exercise() {
    var files:res = std::mem::null_alloc<Holder>(3);
    var zero:res<File> = 0;
    var h = Holder{zero};
    files[1] = h;
    var next:res<File> = 4;
    files[1] = Holder{next};
    var empty:res<File> = -1;
}
func main()->i32 {
    exercise();
    return 0;
}
"#,
    );
    assert!(out.status.success(), "{out:?}");
    assert!(out.stdout.ends_with(b"04"), "{out:?}");
}

#[test]
fn resource_policy_generic_pointer_release() {
    let out = policy_program(
        r#"
import c_std::io;
resource<T> Handle: $T {
    null = null;
    deconstruct = release<T>(self);
}
#[unsafe]# func<T> release(p:$T) { c_std::io::putchar(88); }
func exercise() {
    var x=42;
    var p:res<Handle,$i32> = @x;
    var empty:res<Handle,$i32> = null;
    var q = p;
}
func main()->i32 { exercise(); return 0; }
"#,
    );
    assert!(out.status.success(), "{out:?}");
    assert!(out.stdout.ends_with(b"X"), "{out:?}");
}

#[test]
fn resource_policy_rejects_invalid_contracts_and_reuse() {
    for (source, diagnostic) in [
        (
            "resource Bad:i32 {no_send=true;null=-1;no_send=false;deconstruct=close(self);}",
            "Duplicate no_send",
        ),
        (
            "resource Bad:i32 {null=-1;no_send=1;deconstruct=close(self);}",
            "Syntax error",
        ),
        (
            "resource Bad:i32 {null=-1;deconstruct=missing(self);}",
            "unknown release function",
        ),
        (
            "resource Bad:i32 {null=-1;deconstruct=close(self);} func close(a:i64) {}",
            "release must accept",
        ),
        (
            "resource Bad:u32 {null=-1;deconstruct=close(self);} func close(a:u32) {}",
            "out of range",
        ),
        (
            "resource File:i32 {null=-1;deconstruct=close(self);} func close(a:i32) {} func test(){var a:res<File> = 0; var b = a; var c = a;}",
            "Use of a moved value",
        ),
        (
            "unit File {}; func test(){var a:res<File> = 1;}",
            "expected a resource policy",
        ),
    ] {
        let out = policy_program(&format!("{source} func main()->i32 {{return 0;}}"));
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains(diagnostic),
            "{out:?}"
        );
    }
}

#[test]
fn resource_policy_initializes_heap_and_partial_arrays() {
    let out = policy_program(
        r#"
import c_std::io;
import std::mem;
resource File:i32{null=-1;deconstruct=close(self);}
#[unsafe]# func close(fd:i32){ c_std::io::putchar(48 + fd); }
#[unsafe]#
func exercise(){
    var a:res<Mem,$mut res<File>> = std::mem::null_alloc<res<File>>(5);
    var b:res<File> = 0;
    a[2]=b;
    var z:res<File> = 2;
    var d:[res<File>:2] = [z];
}
func main()->i32 {exercise();return 0;}
"#,
    );
    assert!(out.status.success(), "{out:?}");
    assert!(out.stdout.ends_with(b"20"), "{out:?}");
}

#[test]
fn ffi_reference_policy_accepts_only_immediate_initializers() {
    let out = policy_program(
        r#"
import c_std::lib;
import c_std::io;
resource Owned:$mut i8 { ffi=only; null=null; no_send=true; deconstruct=release(self); }
resource Mixed:$mut i8 { null=null; ffi=true; deconstruct=release(self); }
resource Borrowed:$mut i8 { null=null; ffi=true; deconstruct=finish(self); }
func finish(p:$mut i8){}
#[unsafe]# func release(p:$mut i8){ c_std::lib::free(p); c_std::io::putchar(88); }
#[unsafe]# func main()->i32{
    var empty:res<Owned> = null;
    var a:res<Owned> = c_std::lib::malloc(8);
    var b = a;
    var c:res<Mixed> = c_std::lib::calloc(1,8);
    var x:i8=0;
    var ordinary:res<Borrowed> = @mut x;
    return 0;
}
"#,
    );
    assert!(
        out.status.success() && out.stdout.ends_with(b"XX"),
        "{out:?}"
    );

    for (policy, init, expected) in [
        ("", "c_std::lib::malloc(8)", "forbids FFI"),
        ("ffi=false;", "c_std::lib::malloc(8)", "forbids FFI"),
        ("ffi=only;", "@mut x", "requires a direct FFI"),
        ("ffi=only;", "local(@mut x)", "requires a direct FFI"),
        ("ffi=only;", "p", "without an intermediate"),
        ("ffi=true;", "p", "without an intermediate"),
        ("", "q", "without an intermediate"),
        ("ffi=true;ffi=false;", "@mut x", "Duplicate ffi"),
    ] {
        let source = format!(
            r#"
import c_std::lib;
resource Handle:$mut i8 {{null=null;{policy}deconstruct=close(self);}}
func close(p:$mut i8){{}}
#[c_abi]# func local(p:$mut i8)->$mut i8{{return p;}}
#[unsafe]# func main()->i32{{
    var x:i8=1;
    var p=c_std::lib::malloc(8);
    var q=@mut x;
    var h:res<Handle> = {init};
    return 0;
}}
"#
        );
        let out = policy_program(&source);
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains(expected),
            "{policy} {init}: {out:?}"
        );
    }
}

#[test]
fn create_moves_and_delete_drops_once() {
    let out = policy_program(
        r#"
import std::mem;
import c_std::io;
resource Token:i32 {null=-1;deconstruct=release(self);}
#[unsafe]# func release(id:i32){c_std::io::putchar(id);}
unit Object {pub token:res<Token>;};
#[unsafe]# func main()->i32{
    var t:res<Token> = 65;
    var obj=Object{t};
    var p=std::mem::unsafe_create(obj);
    std::mem::unsafe_delete(p);
    var t2:res<Token> = 66;
    var p2=std::mem::unsafe_create(Object{t2});
    std::mem::unsafe_delete(p2);
    var q=std::mem::unsafe_create(42);
    var r=std::mem::address<i32>(std::mem::get_addr(q));
    val n=$r;
    std::mem::unsafe_delete(q);
    return n-42;
}
"#,
    );
    assert!(
        out.status.success() && out.stdout.ends_with(b"AB") && !out.stdout.ends_with(b"AAB"),
        "{out:?}"
    );
}

#[path = "resources/temporaries.rs"]
mod temporaries;
