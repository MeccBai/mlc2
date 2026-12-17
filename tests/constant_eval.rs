#![cfg(windows)]
mod support;
use std::{
    fs,
    process::{Command, Output},
};
fn compile(source: &str, triplet: &str) -> (tempfile::TempDir, Output) {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("main.mml"), source).unwrap();
    fs::write(root.path().join("config.toml"), "").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root.path())
        .env("MLC", support::library())
        .args([
            "ll",
            "main.mml",
            "--triplet",
            triplet,
            "--config",
            "config.toml",
        ])
        .output()
        .unwrap();
    (root, output)
}
const HOST: &str = mlc_manifest::Target::host().triplet();

#[test]
fn global_val_folds_const_calls_before_dynamic_initialization() {
    let (root, output) = compile(
        "global val answer=twice(base)+2;global const base=20;const func twice(n:i32)->i32{return n*2;}func main()->i32{return answer;}",
        HOST,
    );
    success(&output);
    let text = ir(&root, HOST);
    assert!(
        text.contains("global i32 42,") && !text.contains(".mlc.init.1"),
        "{text}"
    );
}

#[test]
fn ctfe_size_matches_the_target_in_the_host_worker() {
    let target = "i686-pc-windows-msvc";
    let (root, output) = compile(
        "const func width()->u64{return size<$i8>();} func main()->i32{const n=width();return cast<i32>(n);}",
        target,
    );
    success(&output);
    assert!(ir(&root, target).contains("store i64 4,"));
}

#[test]
fn ctfe_rejects_pointer_results_before_execution() {
    for source in [
        "const func p()->$i32{return null;} func main(){const x=p();}",
        "unit Box{pub p:$i32;}; const func f()->Box{return Box{null};} func main(){const x=f();}",
    ] {
        let (_, output) = compile(source, HOST);
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("results cannot contain pointers"),
            "{output:?}"
        );
    }
}

#[test]
fn ctfe_updates_string_view_slots_in_a_stack_array() {
    let source = r#"const func<T> split(pattern:str, seed:T)->T {
            var parts=seed;
            parts[0]=str::from_parts(str::as_ptr(pattern),cast<u64>(1));
            return parts;
        }
        func main()->i32 {
            const seed:[str:2]=["long","tail"];
            const parts=split("abc",seed);
            return cast<i32>(str::len(parts[0]));
        }"#;
    let (root, output) = compile(source, HOST);
    success(&output);
    let ir = ir(&root, HOST);
    assert!(ir.contains("alloca [2 x { ptr, i64 }]"), "{ir}");
    assert!(ir.contains(r#"c"\61\00""#), "{ir}");
    assert!(
        ir.lines()
            .any(|line| line.contains("insertvalue { ptr, i64 }") && line.ends_with(", i64 1, 1")),
        "{ir}"
    );
    let (_, output) = compile(
        r#"func main(){var parts:[const str:1]=["a"];parts[0]="b";}"#,
        HOST,
    );
    assert!(!output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("not writable"),
        "{output:?}"
    );
}

fn ir(root: &tempfile::TempDir, target: &str) -> String {
    fs::read_to_string(
        root.path()
            .join("build/ll/default")
            .join(target)
            .join("main.ll"),
    )
    .unwrap()
}
fn success(output: &Output) {
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
#[test]
fn native_constants_execute_loops_recursion_generics_and_nested_calls() {
    let (root, output) = compile(
        "const func square(x:i32)->i32{return x*x;}const func<T> identity(x:T)->T{return x;}const func factorial(n:i32)->i32{if(n<=1){return 1;}return n*factorial(n-1);}const func sum(n:i32)->i32{var i=0;var total=0;while(i<n){total+=square(i);i+=1;}return total;}func main()->i32{const a=sum(5)+factorial(5);const b=identity<i32>(a);return b;}",
        HOST,
    );
    success(&output);
    assert!(ir(&root, HOST).contains("store i32 150"));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("uses pointers"));
}
#[test]
fn native_constants_copy_strings_floats_arrays_and_large_aggregate_returns() {
    let (root, output) = compile(
        r#"unit Pair{pub a:i64;pub b:i64;};const func pair()->Pair{return Pair{cast<i64>(1234567890123),cast<i64>(7)};}const func array()->[i32:3]{return [3,4,5];}const func number(x:f64)->f64{return x+0.5;}const func text(x:str)->str{return x;}func main()->i32{const p=pair();const a=array();const n=number(2.0);const s=text("中\0x");return a[0];}"#,
        HOST,
    );
    success(&output);
    let ir = ir(&root, HOST);
    assert!(ir.contains("1234567890123"));
    assert!(ir.contains("0x4004000000000000"));
}
#[test]
fn local_pointers_are_unrestricted() {
    let (root, output) = compile(
        "const func pointer()->i32{var a=4;val p=@mut a;$p+=3;return a;}func main()->i32{const result=pointer();return result;}",
        HOST,
    );
    success(&output);
    assert!(ir(&root, HOST).contains("store i32 7"));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("uses pointers"));
}
#[test]
fn constant_functions_reject_runtime_globals() {
    for (source, message) in [
        (
            "global val shared=1;func helper()->i32{return shared;}const func bad()->i32{return helper();}func main()->i32{const x=bad();return x;}",
            "cannot access global val bindings",
        ),
        (
            "global val shared=1;const func bad()->i32{return shared;}func main()->i32{const x=bad();return x;}",
            "const functions cannot access global val bindings",
        ),
        (
            "global val shared=1;const func bad()->i32{val local=shared;return local;}func main()->i32{return 0;}",
            "const functions cannot access global val bindings",
        ),
        (
            "global val shared=\"text\";const func bad()->str{return shared;}func main(){}",
            "const functions cannot access global val bindings",
        ),
    ] {
        let (_, output) = compile(source, HOST);
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(message),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn ctfe_walks_ordinary_helpers_and_replays_opt_in_output() {
    let source = r#"
import std::ctfe;
func helper(x:i32)->i32 { std::ctfe::print!("CTFE-"); std::ctfe::print!("hello"); return x+1; }
const func value()->i32 { return helper(41); }
func main()->i32 { const result=value(); return result; }
"#;
    let (root, silent) = compile(source, HOST);
    success(&silent);
    assert!(!String::from_utf8_lossy(&silent.stdout).contains("CTFE-hello"));
    let visible = invoke_cached(
        root.path(),
        &["ll", "main.mml", "--triplet", HOST, "--ctfe-out"],
    );
    success(&visible);
    assert!(
        String::from_utf8_lossy(&visible.stdout)
            .lines()
            .any(|line| line == "CTFE-hello")
    );
}

#[test]
fn ctfe_rejects_ffi_in_a_reachable_helper() {
    let (_, output) = compile(
        "#[c_abi]# func foreign()->i32{return 1;}func helper()->i32{return foreign();}const func value()->i32{return helper();}func main()->i32{const x=value();return x;}",
        HOST,
    );
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains("cannot call C functions")
            && error.contains("helper")
            && error.contains("foreign"),
        "{error}"
    );
}

#[test]
fn ctfe_failure_prints_output_without_flag() {
    let (_, output) = compile(
        r#"
import std::ctfe;
const func value()->i32 { std::ctfe::println!("before failed CTFE"); return todo(); }
func main()->i32 { const x=value(); return x; }
"#,
        HOST,
    );
    assert!(!output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stdout.lines().any(|line| line == "before failed CTFE"),
        "{stdout}\n{stderr}"
    );
}
#[test]
fn cross_compilation_allows_scalar_results_from_local_pointer_operations() {
    let target = "aarch64-unknown-linux-gnu";
    let (root, output) = compile(
        "const func twice(x:i32)->i32{return x*2;}func main()->i32{const x=twice(7);return x;}",
        target,
    );
    success(&output);
    assert!(ir(&root, target).contains("store i32 14"));
    assert!(String::from_utf8_lossy(&output.stderr).contains("output target"));
    let (root, output) = compile(
        "const func pointer()->i32{var a=1;val p=@a;return $p;}func main()->i32{const x=pointer();return x;}",
        "i686-pc-windows-msvc",
    );
    success(&output);
    assert!(ir(&root, "i686-pc-windows-msvc").contains("store i32 1"));
}
#[test]
fn imported_constant_functions_have_native_bodies_available() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("math.mml"),
        "export const func twice(n:i32)->i32{return n*2;}",
    )
    .unwrap();
    fs::write(
        root.path().join("main.mml"),
        "import math;func main()->i32{const x=math::twice(21);return x;}",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root.path())
        .args(["ll", "main.mml"])
        .output()
        .unwrap();
    success(&output);
    assert!(ir(&root, HOST).contains("store i32 42"));
}

#[test]
fn cached_nongeneric_constant_functions_keep_their_native_source_bodies() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("math.mml");
    fs::write(&source, "export const func twice(x:i32)->i32{return x*2;}").unwrap();
    fs::write(root.path().join("config.toml"), "").unwrap();
    fs::write(root.path().join("Project.toml"),"[Project]\nName='math'\nVersion='1.0.0'\nOutputDir='build'\n[[Project.Targets]]\nName='math'\nType='lib'\nPublic=['math']\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root.path())
        .env("MLC", root.path())
        .args([
            "install",
            "math",
            "--package-type",
            "static",
            "--archiver",
            "llvm-ar",
            "--config",
            "config.toml",
        ])
        .output()
        .unwrap();
    success(&output);
    assert!(
        root.path()
            .join("packages/math/1.0.0/debug/static/modules/math.mg")
            .is_file()
    );
    fs::remove_file(source).unwrap();
    fs::write(root.path().join("Project.toml"),"[Project]\nName='consumer'\nVersion='1.0.0'\nOutputDir='build'\n[[Project.Targets]]\nName='app'\nEntry='main.mml'\nType='bin'\n[[Project.Targets.Requires]]\nName='math'\nVersion='1.0.0'\nType='Static'\n").unwrap();
    fs::write(
        root.path().join("main.mml"),
        "import math;func main()->i32{const x=math::twice(21);return x;}",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root.path())
        .env("MLC", root.path())
        .args(["run", "app", "--config", "config.toml"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(42), "{output:?}");
}

#[test]
fn pointer_const_calls_are_rejected_outside_const_functions() {
    for source in [
        "const func bad(p:$i32)->i32{return $p;}func main(){var n=1;var result=bad(@n);}",
        "unit Box{pub p:$i32;};const func bad(x:Box)->i32{return 0;}func main(){var n=1;var result=bad(Box{@n});}",
        "unit Box<T>{pub value:T;};const func bad(x:[Box<$i32>:2])->i32{return 0;}func main(){var n=1;var result=bad([Box<$i32>{@n},Box<$i32>{@n}]);}",
        "union Input[i32,$i32];const func bad(x:Input)->i32{return 0;}func main(){var result=bad(Input{1});}",
        "const func<T> bad(x:T)->i32{return 0;}func main(){var n=1;var result=bad<$i32>(@n);}",
    ] {
        let (_, output) = compile(source, HOST);
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("cannot contain pointers"),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
#[test]
fn constant_functions_reject_c_calls_even_when_marked_constant() {
    for modifier in ["", "const "] {
        let source = format!(
            "#[c_abi]# {modifier}func foreign(x:i32)->i32{{return x;}}const func bad()->i32{{return foreign(1);}}func main(){{}}"
        );
        let (_, output) = compile(&source, HOST);
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("cannot call C functions"),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
#[test]
fn constant_evaluation_rejects_direct_c_abi_calls() {
    let (_, output) = compile(
        "#[c_abi]# const func foreign(x:i32)->i32{return x;}func main()->i32{const result=foreign(1);return result;}",
        HOST,
    );
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("cannot call C functions"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
#[test]
fn target_pointer_config_controls_malloc_size_t_width() {
    let target = "i686-pc-windows-msvc";
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("main.mml"),"import std::mem;#[unsafe]# func main()->i32{var p:res=std::mem::alloc<i32>(1);std::mem::dealloc<i32>(p);return 0;}").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root.path())
        .args(["ll", "main.mml", "--triplet", target])
        .env("MLC", support::library())
        .output()
        .unwrap();
    success(&output);
    assert!(
        ir(&root, target).contains("declare ptr @\"malloc\"(i32)")
            || ir(&root, target).contains("declare ptr @malloc(i32)")
    );
}

#[test]
fn typed_bindings_check_the_materialized_const_function_result() {
    let (root, output) = compile(
        "const func value()->i32{return 9;}func main()->i32{const n:u32=value();return cast<i32>(n);}",
        HOST,
    );
    success(&output);
    assert!(ir(&root, HOST).contains("store i32 9"));

    let (_, output) = compile(
        "const func value()->i32{return -1;}func main(){const n:u32=value();}",
        HOST,
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("u32") && stderr.contains("-1"), "{stderr}");
}

#[test]
fn constant_arguments_support_boolean_values_and_aggregate_members() {
    let (root, output) = compile(
        "unit Pair{pub a:i32;pub b:i32;};const func pair()->Pair{return Pair{3,4};}const func pick(value:bool)->i32{if(value){return 30;}return 0;}const func add(x:i32)->i32{return x+1;}func main()->i32{const p=pair();const a:[i32:2]=[add(4),add(5)];const wide:[i64:1]=[add(7)];const value=pick(true)+add(p.a)+add(a[0]);return value;}",
        HOST,
    );
    success(&output);
    let ir = ir(&root, HOST);
    assert!(ir.contains("store i32 40"), "{ir}");
    assert!(ir.contains("store i64 8"), "{ir}");
    assert!(!ir.contains(r#"call i32 @"main::add""#), "{ir}");
}

fn cache_directories(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let directory = root.join("build/ctfe").join(HOST);
    let mut entries = fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.join("cache.toml").is_file())
        .collect::<Vec<_>>();
    entries.sort();
    entries
}
fn invoke_cached(root: &std::path::Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root)
        .env("MLC", support::library())
        .args(args)
        .args(["--config", "config.toml"])
        .output()
        .unwrap()
}
#[test]
fn persistent_constant_cache_skips_codegen_linking_and_worker_on_hits() {
    let source =
        "const func twice(x:i32)->i32{return x*2;}func main()->i32{const x=twice(21);return x;}";
    let (root, output) = compile(source, HOST);
    success(&output);
    let directories = cache_directories(root.path());
    assert_eq!(directories.len(), 1);
    let entry = &directories[0];
    let record: toml::Value =
        toml::from_str(&fs::read_to_string(entry.join("cache.toml")).unwrap()).unwrap();
    assert_eq!(record["temp_ast_hash"].as_str().unwrap().len(), 64);
    assert_eq!(record["optimization"].as_str(), Some("O3-debug"));
    let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
    for name in ["constant.dll", "result.json", "cache.toml"] {
        fs::OpenOptions::new()
            .write(true)
            .open(entry.join(name))
            .unwrap()
            .set_modified(old)
            .unwrap();
    }
    let times = ["constant.dll", "result.json", "cache.toml"]
        .map(|name| fs::metadata(entry.join(name)).unwrap().modified().unwrap());
    success(&invoke_cached(root.path(), &["ll", "main.mml"]));
    assert_eq!(
        times,
        ["constant.dll", "result.json", "cache.toml"]
            .map(|name| fs::metadata(entry.join(name)).unwrap().modified().unwrap())
    );
    fs::write(
        root.path().join("main.mml"),
        format!("// whitespace changes positions, not the native AST\n{source}\n"),
    )
    .unwrap();
    success(&invoke_cached(root.path(), &["ll", "main.mml"]));
    assert_eq!(
        times,
        ["constant.dll", "result.json", "cache.toml"]
            .map(|name| fs::metadata(entry.join(name)).unwrap().modified().unwrap())
    );
    let source = source.replace("return x;}", "const y=twice(22);return x+y;}");
    fs::write(root.path().join("main.mml"), &source).unwrap();
    success(&invoke_cached(root.path(), &["ll", "main.mml"]));
    assert_eq!(cache_directories(root.path()).len(), 2);
    // The cache now fingerprints the whole module, including the new call.
    assert_ne!(
        fs::metadata(entry.join("cache.toml"))
            .unwrap()
            .modified()
            .unwrap(),
        times[2]
    );
    fs::write(root.path().join("main.mml"), source.replace("x*2", "x*3")).unwrap();
    success(&invoke_cached(root.path(), &["ll", "main.mml"]));
    let updated: toml::Value =
        toml::from_str(&fs::read_to_string(entry.join("cache.toml")).unwrap()).unwrap();
    assert_ne!(record["temp_ast_hash"], updated["temp_ast_hash"]);
    assert!(ir(&root, HOST).contains("store i32 63"));
    assert!(ir(&root, HOST).contains("store i32 66"));
}
#[test]
fn persistent_constant_cache_rebuilds_corruption_and_respects_output_roots() {
    let (root, output) = compile(
        "const func answer()->i32{return 42;}func main()->i32{const x=answer();return x;}",
        HOST,
    );
    success(&output);
    let entry = cache_directories(root.path()).pop().unwrap();
    for name in ["constant.dll", "result.json", "cache.toml"] {
        fs::write(entry.join(name), "broken").unwrap();
        success(&invoke_cached(root.path(), &["ll", "main.mml"]));
        assert!(ir(&root, HOST).contains("store i32 42"));
        assert!(
            fs::read(entry.join("constant.dll"))
                .unwrap()
                .starts_with(b"MZ")
        );
        let _: toml::Value =
            toml::from_str(&fs::read_to_string(entry.join("cache.toml")).unwrap()).unwrap();
    }
    success(&invoke_cached(
        root.path(),
        &["ll", "main.mml", "--release", "-o", "custom"],
    ));
    let directory = root.path().join("custom/ctfe").join(HOST);
    assert_eq!(fs::read_dir(directory).unwrap().count(), 1);
}

#[test]
fn wide_integer_const_functions_normalize_literal_operands() {
    let (root, output) = compile(
        "const func square(x:i64)->i64{return x*x;}const func sum_squares(n:i64)->i64{var i:i64=0;var total:i64=0;while(i<n){total+=square(i);i+=1;}return total;}const func factorial(n:i64)->i64{if(n<=1){return 1;}return n*factorial(n-1);}func ordinary(n:i64)->i64{if(1>=n){return 1;}return n*ordinary(n-1);}func main()->i32{const n:i64=10000;const sum=sum_squares(n);const product=factorial(cast<i64>(10));return 0;}",
        HOST,
    );
    success(&output);
    let ll = ir(&root, HOST);
    assert!(ll.contains("store i64 333283335000"));
    assert!(ll.contains("store i64 3628800"));
}

#[test]
fn constant_functions_can_read_global_constants_and_cache_tracks_changes() {
    let source = "global const base=6;global const shared=base*7;const func answer()->i32{return shared;}func main()->i32{const result=answer();return result;}";
    let (root, output) = compile(source, HOST);
    success(&output);
    assert!(ir(&root, HOST).contains("store i32 42"));
    fs::write(
        root.path().join("main.mml"),
        source.replace("base=6", "base=8"),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root.path())
        .args(["ll", "main.mml"])
        .output()
        .unwrap();
    success(&output);
    assert!(ir(&root, HOST).contains("store i32 56"));
}

#[test]
fn global_constants_need_an_immediate_value_in_the_ctfe_worker() {
    let (_, output) = compile(
        "const func twice(x:i32)->i32{return x*2;}global const shared=twice(21);func main()->i32{return shared;}",
        HOST,
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{output:?}");
    assert!(
        stderr.contains("A const initializer must be a compile-time constant"),
        "{stderr}"
    );
}

#[test]
fn const_functions_allow_reference_parameters_and_internal_aliasing() {
    let (root, output) = compile(
        "unit Box{pub p:$mut i32;};const func unused(p:$i32)->i32{return $p;}const func<T> write(a:$mut T,b:$T,value:T)->T{$a=value;return $b;}const func nested(box:Box)->i32{return write<i32>(box.p,@box.p[0],17);}const func calculate()->i32{var a=9;return nested(Box{@mut a});}func main()->i32{const result=calculate();return result;}",
        HOST,
    );
    success(&output);
    assert!(ir(&root, HOST).contains("store i32 17"));
}
#[test]
fn reference_const_calls_do_not_fall_back_to_runtime() {
    for source in [
        "const func read(p:$i32)->i32{return $p;}func runtime(p:$i32)->i32{return read(p);}func main(){}",
        "const func update(p:$mut i32){$p+=1;}func main(){var n=1;update(@mut n);}",
        "const func read(p:$i32)->i32{return $p;}global const n=1;global const result=read(@n);func main(){}",
    ] {
        let (_, output) = compile(source, HOST);
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("outside a const function"),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn ctfe_cache_tracks_debug_semantics_across_profiles() {
    let (root, output) = compile(
        "import std::builtin;const func answer()->i32{if(std::builtin::is_debug()){return 42;}return 43;}func main()->i32{const result=answer();return result;}",
        HOST,
    );
    success(&output);
    let entries = cache_directories(root.path());
    assert_eq!(entries.len(), 1);
    let entry = &entries[0];
    let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
    for name in ["constant.dll", "result.json", "cache.toml"] {
        fs::OpenOptions::new()
            .write(true)
            .open(entry.join(name))
            .unwrap()
            .set_modified(old)
            .unwrap();
    }
    let times = || {
        ["constant.dll", "result.json", "cache.toml"]
            .map(|name| fs::metadata(entry.join(name)).unwrap().modified().unwrap())
    };
    let debug_times = times();
    for flag in ["--debug", "--default"] {
        success(&invoke_cached(root.path(), &["ll", "main.mml", flag]));
        assert_eq!(cache_directories(root.path()), entries);
        assert_eq!(debug_times, times(), "{flag}");
    }
    assert!(ir(&root, HOST).contains("i32 42"));
    success(&invoke_cached(
        root.path(),
        &["ll", "main.mml", "--release"],
    ));
    let release_ir = fs::read_to_string(
        root.path()
            .join("build/ll/release")
            .join(HOST)
            .join("main.ll"),
    )
    .unwrap();
    assert!(release_ir.contains("i32 43"), "{release_ir}");
    let record: toml::Value =
        toml::from_str(&fs::read_to_string(entry.join("cache.toml")).unwrap()).unwrap();
    assert_eq!(record["optimization"].as_str(), Some("O3-release"));
    assert_ne!(debug_times, times());
    let release_times = times();
    for args in [
        vec!["ll", "main.mml", "--release"],
        vec!["ll", "main.mml", "--rel-with-info"],
    ] {
        success(&invoke_cached(root.path(), &args));
        assert_eq!(release_times, times(), "{args:?}");
    }
    success(&invoke_cached(
        root.path(),
        &["ll", "main.mml", "--default"],
    ));
    assert!(ir(&root, HOST).contains("i32 42"));
    assert!(
        !root
            .path()
            .join("build/objects/default")
            .join(HOST)
            .join("ctfe")
            .exists()
    );
    let target = "x86_64-pc-windows-gnu";
    success(&invoke_cached(
        root.path(),
        &["ll", "main.mml", "--triplet", target],
    ));
    assert_eq!(
        fs::read_dir(root.path().join("build/ctfe").join(HOST))
            .unwrap()
            .count(),
        1
    );
    assert!(!root.path().join("build/ctfe").join(target).exists());
}

#[test]
fn const_function_precondition_runs_with_the_actual_ctfe_argument() {
    let source = "const func identity(n:i32)->i32{return n;} const func checked(n:i32)->i32 pre value = identity(n) check value>0 {return value;} func main()->i32{const value=checked(7);return value;}";
    let (root, output) = compile(source, HOST);
    success(&output);
    assert!(ir(&root, HOST).contains("i32 7"));
    let (_, output) = compile(&source.replace("checked(7)", "checked(0)"), HOST);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("precondition returned false"),
        "{output:?}"
    );
}

#[test]
fn non_value_ctfe_argument_is_reported_at_the_argument() {
    let source =
        "const func pick(x:bool)->bool{return x;}\nfunc main(){const result=pick(!false);}";
    let (_, output) = compile(source, HOST);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{output:?}");
    assert!(
        stderr.contains("const function arguments must evaluate to constant values"),
        "{stderr}",
    );
    assert!(stderr.contains("main.mml:2:"), "{stderr}");
}

#[test]
fn ctfe_enum_argument_uses_discriminant_payload_instead_of_ordinal() {
    let (root, output) = compile(
        "enum Status(i32){On(42),Off(17)}; const func read(status:Status)->i32{return status.value();} func main()->i32{const result=read(Status::On);return result;}",
        HOST,
    );
    success(&output);
    assert!(ir(&root, HOST).contains("store i32 42"));
}

#[test]
fn const_function_accepts_generic_constants_in_worker() {
    let (root, output) = compile(
        r#"
        unit<const N:u64> Buffer{pub data:[i32:N];};
        const func<const N:u64> get()->u64{return N;}
        const func<const N:u64> buffer()->Buffer<N>{var values:[i32:N]=[8];return Buffer<N>{values};}
        func main()->i32{const v=get<8>();const w=buffer<2>();return cast<i32>(v)+w.data[0];}
        "#,
        HOST,
    );
    success(&output);
    let ir = ir(&root, HOST);
    assert!(
        ir.contains("store i64 8,") || ir.contains("store i32 8,"),
        "{ir}"
    );
}

#[test]
fn reports_each_ctfe_arithmetic_failure() {
    let (_, output) = compile(
        r#"const func add(a:i32,b:i32)->i32{return a+b;}
const func divide(a:i32,b:i32)->i32{return a/b;}
const func remainder(a:i32,b:i32)->i32{return a%b;}
func main()->i32{
    const z=remainder((-2147483647-1),-1);
    const w=divide((-2147483647-1),-1);
    const x=add(2147483647,1);
    const y=divide(1,0);
    return 0;
}"#,
        HOST,
    );
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    for message in [
        "[Safe] integer overflow",
        "[Safe] division by zero",
        "MIN / -1",
        "MIN % -1",
        "4 errors generated",
    ] {
        assert_eq!(errors.matches(message).count(), 1, "{errors}");
    }
    assert!(!errors.contains("MaxTime"), "{errors}");
}

#[test]
fn immediate_const_overflow_is_not_a_nonconstant_initializer() {
    let (_, output) = compile("func main()->i32{const value=2147483647+1;return 0;}", HOST);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(
        errors.contains("integer overflow in constant expression"),
        "{errors}"
    );
    assert!(errors.contains("1 error generated"), "{errors}");
}
