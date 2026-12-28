#![cfg(windows)]
mod support;
use mlc_builder::llvm::IrCompiler;
use mlc_manifest::Target;
use std::{fs, process::Command};

#[test]
fn callable_example_runs_with_both_callback_kinds() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("main.mml"),
        include_str!("../crates/examples/sources/function_pointers.mml"),
    )
    .unwrap();
    fs::write(root.path().join("config.toml"), "").unwrap();
    let build = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root.path())
        .env("MLC", support::library())
        .args(["build", "main.mml", "--config", "config.toml"])
        .output()
        .unwrap();
    assert!(build.status.success(), "{build:?}");
    let run = Command::new(root.path().join("build/default/main.exe"))
        .output()
        .unwrap();
    assert!(run.status.success(), "{run:?}");
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "answer=42");
}

#[test]
fn ordinary_generic_and_c_abi_function_pointers_run() {
    let root = tempfile::tempdir().unwrap();
    let source = r#"
import c_std::io;
func max(a:i32,b:i32)->i32 { if(a>b){return a;}else{return b;} }
func<T> identity(a:T)->T { return a; }
func other(a:i32,b:i32)->i32 { return a+b; }
func apply(f:func(i32,i32)->i32)->i32 { return function_call(f,4,7); }
func make()->func(i32,i32)->i32 { return function_get(max); }
func<T> apply_typed(f:func(T)->T,x:T)->T { return function_call(f,x); }
unit TypedHolder<T> {pub callback:func(T)->T;};
global val global_ptr=function_get(max);
unit Holder<F> { pub callback:F; };
generic Callable(F) = interface F { #[operator(Call)]# func invoke($self,a:i32,b:i32)->i32; };
func<F:Callable> invoke(f:F)->i32 { return f(4,7); }
unit Counter {pub count:i32;}
impl Counter {
    #[operator(CallMut)]#
    pub func next($mut self)->i32 {self->count+=1;return self->count;}
}
unit Offset {pub n:i32;}
impl Offset {
    #[operator(Call)]#
    pub func sum($self,a:i32,b:i32)->i32 {return self->n+a+b;}
}
unit Once {pub n:i32;}
impl Once {
    #[operator(CallOnce)]#
    pub func take(self)->i32{return self.n;}
}
func factory()->Offset{return Offset{1};}
func<F:Callable> check_holder(ptr:F)->i32 {
    var holder=Holder<F>{ptr};
    if(holder.callback(4,7)!=11){return 5;}
    var borrowed=@holder;
    if(borrowed->callback(4,7)!=11){return 6;}
    return 0;
}
#[unsafe]# func main()->i32 {
    var c=Counter{0};
    if c()!=1 {return 21;}
    if c()!=2 {return 22;}
    if invoke(Offset{1})!=12 {return 23;}
    if factory()(3,4)!=8 {return 24;}
    val once=Once{3};
    if once()!=3 {return 25;}
    val callbacks=[function_get(max),function_get(other)];
    if callbacks[1](4,7)!=11 {return 26;}
    if make()(4,7)!=7 {return 27;}
    if(global_ptr(4,7)!=7){return 8;}
    var ptr:func(i32,i32)->i32=make();
    if(apply(ptr)!=7){return 9;}
    var typed=TypedHolder<u32>{function_get<u32>(identity)};
    if(apply_typed(typed.callback,cast<u32>(42))!=cast<u32>(42)){return 10;}
    if(function_call(ptr,4,7)!=7){return 1;}
    ptr=function_get(other);
    if(function_call(ptr,4,7)!=11){return 2;}
    var ptr_i=function_get<u32>(identity);
    if(function_call(ptr_i,cast<u32>(42))!=cast<u32>(42)){return 3;}
    if(invoke(function_get(max))!=7){return 4;}
    if(check_holder(ptr)!=0){return 5;}
    var refs=@ptr;
    if(function_call($refs,4,7)!=11){return 7;}
    var print=function_get(c_std::io::printf);
    function_call(print,const_c_str("function pointer: %d\n"),function_call(ptr,4,7));
    return 0;
}
"#;
    fs::write(root.path().join("main.mml"), source).unwrap();
    let lib = support::library();
    let build = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root.path())
        .args(["ll", "main.mml"])
        .env("MLC", lib)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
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
    let executable = root.path().join("function_pointer.exe");
    let link = support::link(&objects, &executable);
    assert!(
        link.status.success(),
        "{}",
        String::from_utf8_lossy(&link.stderr)
    );
    let run = Command::new(executable).output().unwrap();
    assert!(
        run.status.success(),
        "exit={:?}; {}",
        run.status.code(),
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run.stdout).replace("\r\n", "\n"),
        "function pointer: 11\n"
    );
}
