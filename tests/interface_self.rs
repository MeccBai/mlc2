#![cfg(windows)]

mod support;
use mlc_builder::llvm::IrCompiler;
use mlc_manifest::Target;
use std::path::Path;
use std::{fs, process::Command};

fn compile(source: &str, root: &Path) -> std::process::Output {
    fs::write(root.join("main.mml"), source).unwrap();
    Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root)
        .args(["ll", "main.mml"])
        .env("MLC", support::library())
        .output()
        .unwrap()
}

#[test]
fn owned_method_cannot_take_a_borrowed_receiver_or_reuse_a_moved_resource() {
    for (source, expected) in [
        (
            "unit P{};impl P { pub func take(self){} }func main(){var p=P{};var q=@p;q->take();}",
            "by-value method",
        ),
        (
            "import std;func main(){var x=std::Option<std::String>{std::String::new()};var a=x.unwrap();var b=x.unwrap();}",
            "moved value",
        ),
        (
            "import std::meta;generic G(T) = interface T {func take(self);};unit P{};impl P { pub func take(self){} }global const Tab=std::meta::VTable(G,P);func main(){}",
            "virtual method must borrow",
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        let out = compile(source, root.path());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && stderr.contains(expected),
            "{stderr}"
        );
    }
}

#[test]
fn borrowed_self_is_an_ordinary_borrow_in_interface_bodies_and_calls() {
    let root = tempfile::tempdir().unwrap();
    let output = compile(
        r#"
unit Counter { value:i32; };
impl Counter {
    func new(value:i32)->Counter { return Counter{value}; }
    pub func read($self)->i32 { return self->value; }
    pub func set($mut self, value:i32) { self->value=value; }
}
impl i32 {
    pub func read($self)->i32 { return $self; }
    pub func set($mut self, value:i32) { $self=value; }
}
func main()->i32 {
    var counter=Counter::new(1);
    counter.set(10);
    var pointer=@mut counter;
    pointer->set(20);
    pointer->read();
    if(counter.read()!=20){return 1;}
    var integer=40;
    integer.set(50);
    if(integer.read()!=50){return 2;}
    return 0;
}
"#,
        root.path(),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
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
            compiler
                .emit(fs::read_to_string(path).unwrap(), &object)
                .unwrap();
            objects.push(object);
        }
    }
    let executable = root.path().join("self.exe");
    let link = support::link(&objects, &executable);
    assert!(
        link.status.success(),
        "{}",
        String::from_utf8_lossy(&link.stderr)
    );
    assert_eq!(Command::new(executable).status().unwrap().code(), Some(0));
}

#[test]
fn readonly_self_and_receivers_cannot_mutate_the_owner() {
    for source in [
        "unit A { value:i32; }; impl A { func set($self) { self->value=1; } } func main(){}",
        "impl i32 { pub func set($mut self) { $self=1; } } func main(){val n=0; n.set();}",
        "impl i32 { pub func set($mut self) { $self=1; } } func main(){var n=0; val p=@n; p->set();}",
    ] {
        let root = tempfile::tempdir().unwrap();
        let output = compile(source, root.path());
        assert!(!output.status.success(), "{source}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("error:"), "{stderr}");
        assert!(!stderr.contains("GenerationErrors"), "{stderr}");
    }
}
