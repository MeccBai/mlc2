#![cfg(windows)]
mod support;
use std::{
    fs,
    process::{Command, Output},
};

fn run(main: &str, others: &[(&str, &str)], mode: &str) -> Output {
    let root = tempfile::tempdir().unwrap();
    for (name, source) in others {
        fs::write(root.path().join(name), source).unwrap();
    }
    fs::write(root.path().join("main.mml"), main).unwrap();
    Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root.path())
        .args(["run", "main.mml", mode])
        .env("MLC", support::library())
        .output()
        .unwrap()
}

#[test]
fn generic_implementation() {
    let result = run(
        r#"import std::meta;
generic Get(S, T) = interface S {func get($self)->T;};
unit<T> Wrapper {pub data:T;};
impl Wrapper<T> {
    pub func get($self)->T{return self->data;}
}
global const Table=std::meta::VTable(Get<i32>,Wrapper<i32>);
func main()->i32 {
 var a=Wrapper<i32>{42};
 var p=std::meta::VPtr(Table,@a);
 return p->get()-42;
}"#,
        &[],
        "--default",
    );
    assert!(result.status.success(), "{result:?}");
}

const SAMPLE: &str = r#"import std::meta;
generic Able(S, T) = interface S {
    func get($self) -> T;
    func set($mut self, n:T);
};
unit A { pub x:i32; };
impl A {
    pub func get($self)->i32 {return self->x;}
    pub func set($mut self,n:i32){self->x=n;}
}
unit B { pub y:i32; };
impl B {
    pub func get($self)->i32 {return self->y+1;}
    pub func set($mut self,n:i32){self->y=n;}
}
global const Ables = std::meta::VTable(Able<i32>, A, B);
func read(p:std::meta::VPtr<Able<i32>>) -> i32 { return p->get(); }
func main()->i32 {
    var a=A{5};
    var b=B{2};
    var p=std::meta::VMutPtr(Ables,@mut a);
    p->set(39);
    var q=std::meta::VPtr(Ables,@b);
    return read(p)+read(q)-42;
}"#;
const MEM: &str = r#"import std::meta;
import std::mem;
generic Able(S, T) = interface S {
    func get($self) -> T;
    func set($mut self, n:T);
};
unit A { pub x:i32; };
impl A {
    pub func get($self)->i32 {return self->x;}
    pub func set($mut self,n:i32){self->x=n;}
}
unit B { pub y:i32; };
impl B {
    pub func get($self)->i32 {return self->y+1;}
    pub func set($mut self,n:i32){self->y=n;}
}
global const T = std::meta::ResVTable(Mem, Able<i32>, A, B);
func read(p:std::meta::VPtr<Able<i32>>)->i32 {return p->get();}
#[unsafe]# func main()->i32 {
    var a:res = std::mem::alloc<A>(1);
    $a = A{5};
    var p:res = std::meta::ResVPtr(T,a);
    p->set(42);
    return read(p)-42;
}"#;

#[test]
fn dynamic_calls_with_separate_tables_and_generic_arguments() {
    let result = run(
        r#"import std::meta; import contract; import one;
unit B { pub x:i32; };
impl B {
    pub func get($self)->i32{return self->x+1;}
    pub func set($mut self,n:i32){self->x=n;}
}
global const Table=std::meta::VTable(contract::Able<i32>,B);
func read(p:std::meta::VPtr<contract::Able<i32>>)->i32{return p->get();}
func main()->i32{
    var a=one::A{20};
    var b=B{21};
    var p=std::meta::VPtr(one::Table,@a);
    var q=std::meta::VPtr(Table,@b);
    return read(p)+read(q)-42;
}"#,
        &[
            (
                "contract.mml",
                r#"export generic Able(S, T) = interface S { func get($self)->T; func set($mut self,n:T); };"#,
            ),
            (
                "one.mml",
                r#"import std::meta; import contract;
export unit A {pub x:i32;};
impl A {
    pub func get($self)->i32{return self->x;}
    pub func set($mut self,n:i32){self->x=n;}
}
export global const Table=std::meta::VTable(contract::Able<i32>,A);"#,
            ),
        ],
        "--release",
    );
    assert!(result.status.success(), "{result:?}");
}

#[test]
fn virtual_resource_keeps_element_count_and_moves_once() {
    let result = run(
        r#"import std::meta;
import std::mem;
import c_std::io;
resource File:i32{null=-1;deconstruct=close(self);}
#[unsafe]# func close(fd:i32){ c_std::io::putchar(48 + fd); }
generic Able(T) = interface T { func get($self)->i32; };
unit A {pub file:res<File>;};
impl A {
    pub func get($self)->i32{return 42;}
}
global const Owners=std::meta::ResVTable(Mem,Able,A);
#[unsafe]# func exercise(){
    var a:res=std::mem::null_alloc<A>(3);
    var f:res<File> = 1;
    var g:res<File> = 2;
    a[0]=A{f};
    a[2]=A{g};
    var v:res=std::meta::ResVPtr(Owners,a);
    var moved=v;
    var n=moved->get();
}
func main()->i32 {exercise();return 0;}"#,
        &[],
        "--release",
    );
    assert!(result.status.success(), "{result:?}");
    let mut bytes = result
        .stdout
        .rsplit(|&byte| byte == b'\n')
        .next()
        .unwrap()
        .to_vec();
    bytes.sort();
    assert_eq!(bytes, b"12");
}

#[test]
fn read_only_resource_policy() {
    let result = run(
        r#"import std::meta;
generic Able(S, T) = interface S {
    func get($self) -> T;
    func set($mut self, n:T);
};
unit A { pub x:i32; };
impl A {
    pub func get($self)->i32 {return self->x;}
    pub func set($mut self,n:i32){self->x=n;}
}
unit B { pub y:i32; };
impl B {
    pub func get($self)->i32 {return self->y+1;}
    pub func set($mut self,n:i32){self->y=n;}
}
resource<T> Handle: $T { null=null; deconstruct=release<T>(self); }
func<T> release(p:$T) {}
global const T = std::meta::ResVTable(Handle, Able<i32>, A, B);
func read(p:std::meta::VPtr<Able<i32>>)->i32 {return p->get();}
func main()->i32 {
    var a=A{5};
    var h:res<Handle,$A> = @a;
    var p:res = std::meta::ResVPtr(T,h);
    return read(p)-5;
}"#,
        &[],
        "--default",
    );
    assert!(result.status.success(), "{result:?}");
}

#[test]
fn dispatch_and_reborrowing() {
    for source in [SAMPLE, MEM] {
        let result = run(source, &[], "--default");
        assert!(result.status.success(), "{result:?}");
    }
}

#[test]
fn rejects_invalid_dispatch() {
    for (source, diagnostic) in [
        (
            SAMPLE
                .replace(
                    "generic Able(S, T) = interface S",
                    "generic Other(T) = interface T {func get($self)->i32;}; generic Able(S, T) = interface S",
                )
                .replace("VPtr<Able<i32>>", "VPtr<Other>"),
            "Type mismatch",
        ),
        (
            SAMPLE
                .replace("VPtr<Able<i32>>", "VPtr<Able<i64>>")
                .replace("return p->get();", "return 0;"),
            "Type mismatch",
        ),
        (
            SAMPLE.replace(
                "var q=std::meta::VPtr(Ables,@b);",
                "var q=std::meta::VMutPtr(Ables,@b);",
            ),
            "VMutPtr requires a writable reference",
        ),
        (
            SAMPLE.replace("pub func set($mut self,n:i32){self->y=n;}", ""),
            "was not found",
        ),
        (
            String::from(
                "import std::meta; resource File:i32{no_send=true;null=-1;deconstruct=close(self);} func close(fd:i32){} unit Bad{pub f:res<File>;}; generic Empty(T) = interface T {}; global const T=std::meta::VTable(Empty,Bad); func main()->i32{return 0;}",
            ),
            "thread-local",
        ),
        (
            SAMPLE.replace("func main()", "func leak()->std::meta::VPtr<Able<i32>> { var a=A{0}; return std::meta::VPtr(Ables,@a); } func main()"),
            "outlives",
        ),
        (SAMPLE.replace("A, B);", "A, A);"), "appears more than once in table"),
        (SAMPLE.replace("A, B);", "A);"), "not in this table"),
        (
            SAMPLE.replace("return read(p)", "q->set(1); return read(p)"),
            "not writable",
        ),
        (SAMPLE.replace("p->set(39);", "a.x=22;"), "borrow"),
        (
            SAMPLE
                .replace(
                    "p->set(39);",
                    "var copied:std::meta::VPtr<Able<i32>> = p; p->set(39);",
                )
                .replace("return read(p)", "return read(copied)"),
            "borrow",
        ),
        (
            MEM.replace(
                "p->set(42);",
                "var borrowed:std::meta::VPtr<Able<i32>> = p; var moved=p;",
            )
            .replace("return read(p)", "return read(borrowed)"),
            "borrow",
        ),
    ] {
        let result = run(&source, &[], "--default");
        assert!(
            !result.status.success()
                && String::from_utf8_lossy(&result.stderr).contains(diagnostic),
            "{source}\n{result:?}"
        );
    }
}
