#![cfg(windows)]
mod support;
use std::{
    fs,
    process::{Command, Output},
};
fn compile(source: &str, triplet: &str) -> (tempfile::TempDir, Output) {
    let root = tempfile::tempdir().unwrap();
    support::write_modules(root.path(), source);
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
fn borrow_errors_belong_to_the_definition_even_for_unused_const_functions() {
    for (modifier, main) in [
        ("", "return 0;"),
        ("const ", "return 0;"),
        ("const ", "const n = provider::ok(1); return n;"),
    ] {
        let source = format!(
            r#"export {modifier}func bad(x:i32)->i32 {{
    var y = x;
    val p = @y;
    y = 2;
    return $p;
}}
export const func ok(x:i32)->i32 {{ return x; }}
// main.mml
import provider;
func main()->i32 {{ {main} }}"#
        );
        let (_, output) = compile(&source, HOST);
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{source}");
        assert_eq!(
            error.matches("Access conflicts with a live borrow").count(),
            1,
            "{error}"
        );
        assert!(error.contains("provider.mml:4:"), "{error}");
        assert!(!error.contains("main.mml:"), "{error}");
    }
}

#[test]
fn late_instances_are_checked_once_in_their_defining_module() {
    let source = "export func<T> bad(x:T)->i32 {\nvar y=1;\nval p=@y;\ny=2;\nreturn $p;\n}\n// main.mml\nimport provider; func main()->i32{return provider::bad(1)+provider::bad(2);}";
    let (_, output) = compile(source, HOST);
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert_eq!(
        error.matches("Access conflicts with a live borrow").count(),
        1,
        "{error}"
    );
    assert!(error.contains("provider.mml:4:"), "{error}");
}

#[test]
fn host_and_target_use_the_same_reference_contract() {
    for (modifier, main) in [
        ("", "return provider::run();"),
        ("const ", "const n = provider::run(); return n;"),
    ] {
        let source = format!(
            r#"func first(a:'$i32, b:$i32)->'$i32 {{ return a; }}
export {modifier}func run()->i32 {{
    var a = 42;
    var b = 2;
    val p = first(@a, @b);
    b = 3;
    return $p;
}}
// main.mml
import provider;
func main()->i32 {{ {main} }}"#
        );
        let (root, output) = compile(&source, HOST);
        success(&output);
        if !modifier.is_empty() {
            assert!(ir(&root, HOST).contains("store i32 42,"));
        }
        let (_, invalid) = compile(&source.replace("b = 3;", "a = 3;"), HOST);
        let error = String::from_utf8_lossy(&invalid.stderr);
        assert!(!invalid.status.success(), "{source}");
        assert!(
            error.contains("Access conflicts with a live borrow"),
            "{error}"
        );
        assert!(error.contains("provider.mml:6:"), "{error}");
    }
}

#[test]
fn entry_rules_reject_invalid_calls_before_codegen() {
    for (source, expected) in [
        (
            "const func f()->i32{return 1;}func main(){}",
            "must be exported",
        ),
        (
            "export const func f()->i32{return 1;}func main(){const x=f();}",
            "defining module",
        ),
        (
            "export const func f()->i32{return f();}func main(){}",
            "cannot call other const functions",
        ),
        (
            "export const func f()->i32{return 1;}// main.mml\nimport provider;export const func g()->i32{return provider::f();}func main(){}",
            "cannot call other const functions",
        ),
        (
            "export const func f()->i32{return 1;}// main.mml\nimport provider;func main()->i32{return provider::f();}",
            "cannot be called at runtime",
        ),
        (
            "export const func f()->i32{return 1;}// main.mml\nimport provider;func main(){val ptr=function_get(provider::f);}",
            "cannot take the address",
        ),
    ] {
        let (_, result) = compile(source, HOST);
        assert!(!result.status.success(), "{source}");
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(stderr.contains(expected), "{source}: {stderr}");
    }
}

#[test]
fn global_val_folds_const_calls_before_dynamic_initialization() {
    let (root, output) = compile(
        "export const func twice(n:i32)->i32{return n*2;}// main.mml\nimport provider;\nglobal val answer=provider::twice(base)+2;global const base=20;func main()->i32{return answer;}",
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
fn ctfe_size_uses_host_layout_across_targets() {
    let target = "i686-pc-windows-msvc";
    let (root, output) = compile(
        "export const func width()->u64{return size<$i8>();} // main.mml\nimport provider;\nfunc main()->i32{const n=provider::width();return cast<i32>(n);}",
        target,
    );
    success(&output);
    assert!(ir(&root, target).contains(&format!("store i64 {},", std::mem::size_of::<usize>())));
}

#[test]
fn ctfe_rejects_pointer_results_before_execution() {
    for source in [
        "global const n=1; export const func p()->$i32{return @n;} // main.mml\nimport provider;\nfunc main(){const x=provider::p();}",
        "global const n=1; export unit Box{pub p:$i32;}; export const func f()->Box{return Box{@n};} // main.mml\nimport provider;\nfunc main(){const x=provider::f();}",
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
    let source = r#"export const func<const N:u64> split(pattern:str, seed:[str:N])->[str:N] {
            var parts=seed;
            parts[0]=str::from_parts(str::as_ptr(pattern),cast<u64>(1));
            return parts;
        }
        // main.mml
import provider;
func main()->i32 {
            const seed:[str:2]=["long","tail"];
            const parts=provider::split<2>("abc",seed);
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
        "func square(x:i32)->i32{return x*x;}export const func<T> identity(x:T)->T{return x;}export const func factorial(n:i32)->i32{return fac(n);}func fac(n:i32)->i32{if(n<=1){return 1;}return n*fac(n-1);}export const func sum(n:i32)->i32{var i=0;var total=0;while(i<n){total+=square(i);i+=1;}return total;}// main.mml\nimport provider;\nfunc main()->i32{const a=provider::sum(5)+provider::factorial(5);const b=provider::identity<i32>(a);return b;}",
        HOST,
    );
    success(&output);
    assert!(ir(&root, HOST).contains("store i32 150"));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("uses pointers"));
}
#[test]
fn native_constants_copy_strings_floats_arrays_and_large_aggregate_returns() {
    let (root, output) = compile(
        r#"export unit Pair{pub a:i64;pub b:i64;};export const func pair()->Pair{return Pair{cast<i64>(1234567890123),cast<i64>(7)};}export const func array()->[i32:3]{return [3,4,5];}export const func number(x:f64)->f64{return x+0.5;}export const func text(x:str)->str{return x;}// main.mml
import provider;
func main()->i32{const p=provider::pair();const a=provider::array();const n=provider::number(2.0);const s=provider::text("中\0x");return a[0];}"#,
        HOST,
    );
    success(&output);
    let ir = ir(&root, HOST);
    assert!(ir.contains("1234567890123"));
    assert!(ir.contains("0x4004000000000000"));
}
#[test]
fn binary_result_streams_nested_strings_without_host_pointers_or_padding() {
    let (root, output) = compile(
        r#"export unit Packet {pub flag:u8;pub names:[str:2];};
export const func packets(x:str)->[Packet:2] {
    return [Packet{cast<u8>(7), [x, ""]}, Packet{cast<u8>(9), ["中", x]}];
}// main.mml
import provider;
func main()->i32{const data=provider::packets("a\0b");return 0;}"#,
        HOST,
    );
    success(&output);
    let entry = cache_directories(root.path()).pop().unwrap();
    let mut expected = Vec::new();
    for (flag, names) in [(7, ["a\0b", ""]), (9, ["中", "a\0b"])] {
        expected.push(flag);
        for text in names {
            expected.extend_from_slice(&(text.len() as u64).to_ne_bytes());
            expected.extend_from_slice(text.as_bytes());
        }
    }
    assert_eq!(fs::read(entry.join("result.bin")).unwrap(), expected);
    assert!(!entry.join("result.json").exists());
}

#[test]
fn local_pointers_are_unrestricted() {
    let (root, output) = compile(
        "export const func pointer()->i32{var a=4;val p=@mut a;$p+=3;return a;}// main.mml\nimport provider;\nfunc main()->i32{const result=provider::pointer();return result;}",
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
            "global val shared=1;func helper()->i32{return shared;}export const func bad()->i32{return helper();}// main.mml\nimport provider;\nfunc main()->i32{const x=provider::bad();return x;}",
            "cannot access global val bindings",
        ),
        (
            "global val shared=1;export const func bad()->i32{return shared;}// main.mml\nimport provider;\nfunc main()->i32{const x=provider::bad();return x;}",
            "const functions cannot access global val bindings",
        ),
        (
            "global val shared=1;export const func bad()->i32{val local=shared;return local;}// main.mml\nimport provider;\nfunc main()->i32{return 0;}",
            "const functions cannot access global val bindings",
        ),
        (
            "global val shared=\"text\";export const func bad()->str{return shared;}// main.mml\nimport provider;\nfunc main(){}",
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
export const func value()->i32 { return helper(41); }
// main.mml
import provider;
func main()->i32 { const result=provider::value(); return result; }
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
        "#[c_abi]# func foreign()->i32{return 1;}func helper()->i32{return foreign();}export const func value()->i32{return helper();}// main.mml\nimport provider;\nfunc main()->i32{const x=provider::value();return x;}",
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
fn ctfe_error_reports_a_message_and_prevents_a_result() {
    for (args, expected) in [
        ("", "Compile-time evaluation rejected"),
        (r#""unsupported input""#, "unsupported input"),
    ] {
        let (_, output) = compile(
            &format!(
                r#"
import std::ctfe;
export const func value()->i32 {{
    std::ctfe::error!({args});
    return 42;
}}
// main.mml
import provider;
func main()->i32 {{ const x=provider::value(); return x; }}
"#
            ),
            HOST,
        );
        assert!(!output.status.success(), "{output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stdout.contains(expected) && stderr.contains("main.mml"),
            "{stdout}\n{stderr}"
        );
    }
}

#[test]
fn ctfe_failure_prints_output_without_flag() {
    let (_, output) = compile(
        r#"
import std::ctfe;
export const func value()->i32 { std::ctfe::println!("before failed CTFE"); return todo(); }
// main.mml
import provider;
func main()->i32 { const x=provider::value(); return x; }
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
        "export const func twice(x:i32)->i32{return x*2;}// main.mml\nimport provider;\nfunc main()->i32{const x=provider::twice(7);return x;}",
        target,
    );
    success(&output);
    assert!(ir(&root, target).contains("store i32 14"));
    assert_eq!(cache_directories(root.path()).len(), 1);
    assert!(!root.path().join("build/ctfe").join(target).exists());
    let (root, output) = compile(
        "export const func pointer()->i32{var a=1;val p=@a;return $p;}// main.mml\nimport provider;\nfunc main()->i32{const x=provider::pointer();return x;}",
        "i686-pc-windows-msvc",
    );
    success(&output);
    assert!(ir(&root, "i686-pc-windows-msvc").contains("store i32 1"));
}
#[test]
fn ordinary_helpers_can_use_folded_upstream_calls() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("config.toml"), "").unwrap();
    fs::write(
        root.path().join("base.mml"),
        "export const func count()->i32{return 21;}",
    )
    .unwrap();
    fs::write(root.path().join("dep.mml"), "import base; global const first=base::count(); func helper()->i32{const second=base::count();return first+second;}export const func combined()->i32{return helper();}").unwrap();
    fs::write(
        root.path().join("main.mml"),
        "import dep;func main()->i32{const result=dep::combined();return result;}",
    )
    .unwrap();
    success(&invoke_cached(root.path(), &["ll", "main.mml"]));
    assert!(ir(&root, HOST).contains("i32 42"));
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
fn cached_nongeneric_constant_functions_use_the_host_artifact() {
    run_static_ctfe(
        "export const func twice(x:i32)->i32{return x*2;}",
        "math::twice(21)",
        false,
    );
}

#[test]
fn sourceless_generic_ctfe_links_the_defining_modules_host_helper() {
    run_static_ctfe(
        "func twice(x:i32)->i32{return x*2;} export generic Int32(T) = T == i32; export const func<T:Int32> calc(x:T)->i32{return twice(x);}",
        "math::calc<i32>(21)",
        true,
    );
}

fn run_static_ctfe(provider: &str, call: &str, templates: bool) {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("math.mml");
    fs::write(&source, provider).unwrap();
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
    let modules = root.path().join("packages/math/1.0.0/debug/static/modules");
    assert_eq!(modules.join("math.mg").is_file(), templates);
    assert!(modules.join("math.ctfe").is_file());
    fs::remove_file(source).unwrap();
    fs::write(root.path().join("Project.toml"),"[Project]\nName='consumer'\nVersion='1.0.0'\nOutputDir='build'\n[[Project.Targets]]\nName='app'\nEntry='main.mml'\nType='bin'\n[[Project.Targets.Requires]]\nName='math'\nVersion='1.0.0'\nType='Static'\n").unwrap();
    fs::write(
        root.path().join("main.mml"),
        format!("import math;func main()->i32{{const x={call};return x;}}"),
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
        "export const func bad(p:$i32)->i32{return $p;}// main.mml\nimport provider;\nfunc main(){var n=1;var result=provider::bad(@n);}",
        "export unit Box{pub p:$i32;};export const func bad(x:Box)->i32{return 0;}// main.mml\nimport provider;\nfunc main(){var n=1;var result=provider::bad(provider::Box{@n});}",
        "export unit Box<T>{pub value:T;};export const func bad(x:[Box<$i32>:2])->i32{return 0;}// main.mml\nimport provider;\nfunc main(){var n=1;var result=provider::bad([provider::Box<$i32>{@n},provider::Box<$i32>{@n}]);}",
        "export union Input = i32 | $i32;export const func bad(x:Input)->i32{return 0;}// main.mml\nimport provider;\nfunc main(){var result=provider::bad(provider::Input{1});}",
        "export const func<T> bad(x:T)->i32{return 0;}// main.mml\nimport provider;\nfunc main(){var n=1;var result=provider::bad<$i32>(@n);}",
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
    for modifier in ["", "export const "] {
        let source = format!(
            "#[c_abi]# {modifier}func foreign(x:i32)->i32{{return x;}}export const func bad()->i32{{return foreign(1);}}// main.mml\nimport provider;\nfunc main(){{}}"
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
        "#[c_abi]# export const func foreign(x:i32)->i32{return x;}// main.mml\nimport provider;\nfunc main()->i32{const result=provider::foreign(1);return result;}",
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
        "export const func value()->i32{return 9;}// main.mml\nimport provider;\nfunc main()->i32{const n:u32=provider::value();return cast<i32>(n);}",
        HOST,
    );
    success(&output);
    assert!(ir(&root, HOST).contains("store i32 9"));

    let (_, output) = compile(
        "export const func value()->i32{return -1;}// main.mml\nimport provider;\nfunc main(){const n:u32=provider::value();}",
        HOST,
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("u32") && stderr.contains("-1"), "{stderr}");
}

#[test]
fn constant_arguments_support_boolean_values_and_aggregate_members() {
    let (root, output) = compile(
        "export unit Pair{pub a:i32;pub b:i32;};export const func pair()->Pair{return Pair{3,4};}export const func pick(value:bool)->i32{if(value){return 30;}return 0;}export const func add(x:i32)->i32{return x+1;}// main.mml\nimport provider;\nfunc main()->i32{const p=provider::pair();const a:[i32:2]=[provider::add(4),provider::add(5)];const wide:[i64:1]=[provider::add(7)];const value=provider::pick(true)+provider::add(p.a)+provider::add(a[0]);return value;}",
        HOST,
    );
    success(&output);
    let ir = ir(&root, HOST);
    assert!(ir.contains("store i32 40"), "{ir}");
    assert!(ir.contains("store i64 8"), "{ir}");
    assert!(!ir.contains(r#"call i32 @"main::add""#), "{ir}");
}

fn cached_library(entry: &std::path::Path) -> std::path::PathBuf {
    let record: toml::Value =
        toml::from_str(&fs::read_to_string(entry.join("cache.toml")).unwrap()).unwrap();
    entry
        .parent()
        .unwrap()
        .join(record["library_file"].as_str().unwrap())
}
fn cache_files(entry: &std::path::Path) -> [std::path::PathBuf; 3] {
    [
        cached_library(entry),
        entry.join("result.bin"),
        entry.join("cache.toml"),
    ]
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
fn definition_site_applies_to_inferred_bounds_without_changing_ordinary_generics() {
    let method = "impl types::Body { api func get($self)->i32{return self->x;} }";
    for (constant, in_caller) in [(true, false), (true, true), (false, true)] {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        fs::write(root.join("config.toml"), "").unwrap();
        let mut types = "export unit Body{pub x:i32;};".to_owned();
        if !in_caller {
            types.push_str("impl Body { api func get($self)->i32{return self->x;} }");
        }
        fs::write(root.join("types.mml"), types).unwrap();
        let modifier = if constant { "const " } else { "" };
        fs::write(root.join("provider.mml"), format!(
            "import types; generic HasGet(T) = interface T {{func get($self)->i32;}}; export {modifier}func<T:HasGet> read(v:T)->i32{{return v.get();}}"
        )).unwrap();
        let extension = if in_caller { method } else { "" };
        let binding = if constant { "const" } else { "val" };
        fs::write(root.join("main.mml"), format!(
            "import provider;import types;{extension} func main()->i32{{{binding} n=provider::read(types::Body{{42}});return n;}}"
        )).unwrap();
        let output = invoke_cached(root, &["ll", "main.mml"]);
        if constant && in_caller {
            let error = String::from_utf8_lossy(&output.stderr);
            assert!(!output.status.success());
            assert!(
                error.contains("required interface `types::Body::get` was not found"),
                "{error}"
            );
            assert!(error.contains("main.mml:"), "{error}");
        } else {
            success(&output);
        }
    }
}

#[test]
fn ctfe_generic_type_must_be_visible_to_provider() {
    let root = tempfile::tempdir().unwrap();
    for (file, source) in [
        ("config.toml", ""),
        ("types.mml", "export unit Body{pub x:i32;};"),
        (
            "provider.mml",
            "import types; export const func<T> width()->u64{return size<T>();}",
        ),
        (
            "main.mml",
            "import types;import provider;func main()->i32{const n=provider::width<types::Body>();return cast<i32>(n);}",
        ),
    ] {
        fs::write(root.path().join(file), source).unwrap();
    }
    success(&invoke_cached(root.path(), &["ll", "main.mml"]));
    fs::write(
        root.path().join("provider.mml"),
        "import via; export const func<T> width()->u64{return size<T>();}",
    )
    .unwrap();
    let via = root.path().join("via.mml");
    fs::write(&via, "import types;").unwrap();
    let hidden = invoke_cached(root.path(), &["ll", "main.mml"]);
    assert!(
        String::from_utf8_lossy(&hidden.stderr).contains("not visible"),
        "{hidden:?}"
    );
    fs::write(&via, "import types; export using Public = types::Body;").unwrap();
    success(&invoke_cached(root.path(), &["ll", "main.mml"]));
    fs::write(&via, "export import types;").unwrap();
    success(&invoke_cached(root.path(), &["ll", "main.mml"]));
    for ty in ["Body", "[Body:2]"] {
        let (_, output) = compile(
            &format!(
                "export const func<T> width()->u64{{return size<T>();}}// main.mml\nimport provider;\nunit Body{{pub x:i32;}}; func main(){{const n=provider::width<{ty}>();}}"
            ),
            HOST,
        );
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success());
        assert!(
            error.contains("CTFE type argument")
                && error.contains("Body")
                && error.contains("not visible"),
            "{error}"
        );
    }
}
#[test]
fn target_signature_is_checked_before_using_a_host_result_cache_hit() {
    let source = r#"#[os(windows)]# export const func number()->i64{return 4294967297;}
#[os(linux)]# export const func number()->i32{return 2;}
// main.mml
import provider;
func main(){const n=provider::number();}"#;
    let (root, output) = compile(source, HOST);
    success(&output);
    let entries = cache_directories(root.path());
    assert_eq!(entries.len(), 1);
    let output = invoke_cached(
        root.path(),
        &["ll", "main.mml", "--triplet", "aarch64-unknown-linux-gnu"],
    );
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{error}");
    assert!(
        error.contains("CTFE signature mismatch") && error.contains("main.mml:"),
        "{error}"
    );
    assert_eq!(cache_directories(root.path()), entries);
}

fn assert_signature_mismatch(host: &str, target: &str, args: &str) {
    let source = format!(
        "#[os(windows)]# export const func get{host}\n#[os(linux)]# export const func get{target}\n// main.mml\nimport provider;\nfunc main(){{const result=provider::get({args});}}"
    );
    assert_contract_error(&source, "aarch64-unknown-linux-gnu");
}

fn assert_contract_error(source: &str, target: &str) {
    let (_, output) = compile(source, target);
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{source}");
    assert!(
        error.contains("CTFE signature mismatch") && error.contains("main.mml:"),
        "{source}\n{error}"
    );
}

#[test]
fn ctfe_rejects_different_host_parameter_or_result_types() {
    for (host, target, args) in [
        ("(n:u32)->i32{return 1;}", "(n:i32)->i32{return 1;}", "1"),
        (
            "(n:mut str)->i32{return 1;}",
            "(n:str)->i32{return 1;}",
            r#""a""#,
        ),
        (
            "()->[i32:2]{return [1,2];}",
            "()->[i32:3]{return [1,2,3];}",
            "",
        ),
        ("()->f32{return cast<f32>(1.0);}", "()->i32{return 1;}", ""),
        ("()->i32{return 1;}", "(n:i32)->i32{return 1;}", "1"),
    ] {
        assert_signature_mismatch(host, target, args);
    }
}

#[test]
fn ctfe_checks_nested_unit_field_names_order_and_types() {
    for (fields, values) in [
        ("pub b:i32;pub a:i32;", "1,2"),
        ("pub a:i32;pub c:i32;", "1,2"),
        ("pub a:u32;pub b:i32;", "1,2"),
        ("pub a:i32;", "1"),
        ("pub a:i32;pub b:i32;pub c:i32;", "1,2,3"),
    ] {
        let source = format!(
            r#"#[os(windows)]# export unit Pair{{pub a:i32;pub b:i32;}};
#[os(linux)]# export unit Pair{{{fields}}};
export unit Wrapper{{pub nested:[Pair:1];}};
#[os(windows)]# export const func get()->Wrapper{{return Wrapper{{[Pair{{1,2}}]}};}}
#[os(linux)]# export const func get()->Wrapper{{return Wrapper{{[Pair{{{values}}}]}};}}
// main.mml
import provider;
func main(){{const result=provider::get();}}"#
        );
        assert_contract_error(&source, "aarch64-unknown-linux-gnu");
    }
}

#[test]
fn ctfe_checks_all_enum_variants_even_when_only_the_first_is_used() {
    for declaration in [
        "State(u32){A(1),B(2)}",
        "State(i32){A(1),C(2)}",
        "State(i32){A(1),B(3)}",
        "State(i32){A(1)}",
    ] {
        let source = format!(
            r#"#[os(windows)]# export enum State(i32){{A(1),B(2)}};
#[os(linux)]# export enum {declaration};
export const func get()->State{{return State::A;}}
// main.mml
import provider;
func main(){{const result=provider::get();}}"#
        );
        assert_contract_error(&source, "aarch64-unknown-linux-gnu");
    }
}

#[cfg(target_pointer_width = "64")]
#[test]
fn enum_discriminants_must_agree_across_pointer_widths() {
    assert_contract_error(
        "export enum Width(u64){Native(size<$i32>())}; export const func get()->Width{return Width::Native;}// main.mml\nimport provider;\nfunc main(){const result=provider::get();}",
        "i686-pc-windows-msvc",
    );
}

#[test]
fn host_selects_platform_helpers_before_ctfe() {
    let target = "aarch64-unknown-linux-gnu";
    let (root, output) = compile(
        "#[os(windows)]# func platform()->i32{return 42;}\n#[os(linux)]# func platform()->i32{return 17;}\nexport const func selected()->i32{return platform();}// main.mml\nimport provider;\nfunc main()->i32{const x=provider::selected();return x;}",
        target,
    );
    success(&output);
    assert!(ir(&root, target).contains("store i32 42"));
}
#[test]
fn module_entries_share_a_library_and_link_host_helpers() {
    let root = tempfile::tempdir().unwrap();
    for (path, source) in [
        ("config.toml", ""),
        ("helper.mml", "export func add(x:i32)->i32{return x+1;}"),
        (
            "provider.mml",
            "import helper; export const func one(x:i32)->i32{return helper::add(x);} export const func two(x:i32)->i32{return x*2;}",
        ),
        (
            "main.mml",
            "import provider; func main()->i32{const a=provider::one(21);const b=provider::two(10);const c=provider::one(4);return a+b+c;}",
        ),
    ] {
        fs::write(root.path().join(path), source).unwrap();
    }
    success(&invoke_cached(root.path(), &["ll", "main.mml"]));
    let entries = cache_directories(root.path());
    assert_eq!(entries.len(), 3);
    let library = cached_library(&entries[0]);
    assert!(library.is_file());
    assert!(entries.iter().all(|e| cached_library(e) == library));
}
#[test]
fn persistent_constant_cache_skips_codegen_linking_and_worker_on_hits() {
    let source = "export const func twice(x:i32)->i32{return x*2;}// main.mml\nimport provider;\nfunc main()->i32{const x=provider::twice(21);return x;}";
    let (root, output) = compile(source, HOST);
    success(&output);
    let directories = cache_directories(root.path());
    assert_eq!(directories.len(), 1);
    let entry = &directories[0];
    let record: toml::Value =
        toml::from_str(&fs::read_to_string(entry.join("cache.toml")).unwrap()).unwrap();
    assert_eq!(record["temp_ast_hash"].as_str().unwrap().len(), 64);
    assert_eq!(record["optimization"].as_str(), Some("O3"));
    let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
    for path in cache_files(&entry) {
        fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(old)
            .unwrap();
    }
    let times = cache_files(entry).map(|name| fs::metadata(name).unwrap().modified().unwrap());
    success(&invoke_cached(root.path(), &["ll", "main.mml"]));
    assert_eq!(
        times,
        cache_files(entry).map(|name| fs::metadata(name).unwrap().modified().unwrap())
    );
    support::write_modules(
        root.path(),
        &format!("// whitespace changes positions, not the native AST\n{source}\n"),
    );
    success(&invoke_cached(root.path(), &["ll", "main.mml"]));
    assert_eq!(
        times,
        cache_files(entry).map(|name| fs::metadata(name).unwrap().modified().unwrap())
    );
    let source = source.replace("return x;}", "const y=provider::twice(22);return x+y;}");
    support::write_modules(root.path(), &source);
    success(&invoke_cached(root.path(), &["ll", "main.mml"]));
    assert_eq!(cache_directories(root.path()).len(), 2);
    for call in cache_directories(root.path()) {
        assert_eq!(cached_library(&call), cached_library(entry));
    }
    assert_eq!(
        fs::metadata(entry.join("cache.toml"))
            .unwrap()
            .modified()
            .unwrap(),
        times[2]
    );
    support::write_modules(root.path(), &source.replace("x*2", "x*3"));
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
        "export const func answer()->i32{return 42;}// main.mml\nimport provider;\nfunc main()->i32{const x=provider::answer();return x;}",
        HOST,
    );
    success(&output);
    let entry = cache_directories(root.path()).pop().unwrap();
    fs::rename(entry.join("result.bin"), entry.join("result.json")).unwrap();
    fs::write(entry.join("result.json"), b"13").unwrap();
    success(&invoke_cached(root.path(), &["ll", "main.mml"]));
    assert_eq!(
        fs::read(entry.join("result.bin")).unwrap(),
        42i32.to_ne_bytes()
    );
    for path in cache_files(&entry) {
        fs::write(path, "broken").unwrap();
        success(&invoke_cached(root.path(), &["ll", "main.mml"]));
        assert!(ir(&root, HOST).contains("store i32 42"));
        assert!(fs::read(cached_library(&entry)).unwrap().starts_with(b"MZ"));
        let _: toml::Value =
            toml::from_str(&fs::read_to_string(entry.join("cache.toml")).unwrap()).unwrap();
    }
    success(&invoke_cached(
        root.path(),
        &["ll", "main.mml", "--release", "-o", "custom"],
    ));
    let directory = root.path().join("custom/ctfe").join(HOST);
    assert_eq!(
        fs::read_dir(directory)
            .unwrap()
            .filter(|p| p.as_ref().unwrap().path().join("cache.toml").is_file())
            .count(),
        1
    );
}

#[test]
fn wide_integer_const_functions_normalize_literal_operands() {
    let (root, output) = compile(
        "func square(x:i64)->i64{return x*x;}export const func sum_squares(n:i64)->i64{var i:i64=0;var total:i64=0;while(i<n){total+=square(i);i+=1;}return total;}export const func factorial(n:i64)->i64{return ordinary(n);}func ordinary(n:i64)->i64{if(1>=n){return 1;}return n*ordinary(n-1);}// main.mml\nimport provider;\nfunc main()->i32{const n:i64=10000;const sum=provider::sum_squares(n);const product=provider::factorial(cast<i64>(10));return 0;}",
        HOST,
    );
    success(&output);
    let ll = ir(&root, HOST);
    assert!(ll.contains("store i64 333283335000"));
    assert!(ll.contains("store i64 3628800"));
}

#[test]
fn constant_functions_can_read_global_constants_and_cache_tracks_changes() {
    let source = "global const base=6;global const shared=base*7;export const func answer()->i32{return shared;}// main.mml\nimport provider;\nfunc main()->i32{const result=provider::answer();return result;}";
    let (root, output) = compile(source, HOST);
    success(&output);
    assert!(ir(&root, HOST).contains("store i32 42"));
    support::write_modules(root.path(), &source.replace("base=6", "base=8"));
    let output = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root.path())
        .args(["ll", "main.mml"])
        .output()
        .unwrap();
    success(&output);
    assert!(ir(&root, HOST).contains("store i32 56"));
}

#[test]
fn global_constants_can_use_an_upstream_entry() {
    let (root, output) = compile(
        "export const func twice(x:i32)->i32{return x*2;}// main.mml\nimport provider;global const shared=provider::twice(21);func main()->i32{return shared;}",
        HOST,
    );
    success(&output);
    assert!(ir(&root, HOST).contains("i32 42"));
}

#[test]
fn ordinary_ctfe_helpers_allow_reference_parameters_and_internal_aliasing() {
    let (root, output) = compile(
        "export unit Box{pub p:$mut i32;};func<T> write(a:$mut T,b:$T,value:T)->T{$a=value;return $b;}func nested(box:Box)->i32{return write<i32>(box.p,@box.p[0],17);}export const func calculate()->i32{var a=9;return nested(Box{@mut a});}// main.mml\nimport provider;\nfunc main()->i32{const result=provider::calculate();return result;}",
        HOST,
    );
    success(&output);
    assert!(ir(&root, HOST).contains("store i32 17"));
}
#[test]
fn reference_const_calls_do_not_fall_back_to_runtime() {
    for source in [
        "export const func read(p:$i32)->i32{return $p;}// main.mml\nimport provider;\nfunc runtime(p:$i32)->i32{return provider::read(p);}func main(){}",
        "export const func update(p:$mut i32){$p+=1;}// main.mml\nimport provider;\nfunc main(){var n=1;provider::update(@mut n);}",
        "export const func read(p:$i32)->i32{return $p;}// main.mml\nimport provider;\nglobal const n=1;global const result=provider::read(@n);func main(){}",
    ] {
        let (_, output) = compile(source, HOST);
        assert!(!output.status.success());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains("input parameter p cannot contain pointers"),
            "{error}"
        );
        assert!(error.contains("provider.mml:1:"), "{error}");
    }
}

#[test]
fn ctfe_cache_uses_host_release_semantics_across_profiles() {
    let (root, output) = compile(
        "import std::builtin;export const func answer()->i32{if(std::builtin::is_debug()){return 42;}return 43;}// main.mml\nimport provider;\nfunc main()->i32{const result=provider::answer();return result;}",
        HOST,
    );
    success(&output);
    let entries = cache_directories(root.path());
    assert_eq!(entries.len(), 1);
    let entry = &entries[0];
    let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
    for path in cache_files(&entry) {
        fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(old)
            .unwrap();
    }
    let times = || cache_files(entry).map(|name| fs::metadata(name).unwrap().modified().unwrap());
    let debug_times = times();
    for flag in ["--debug", "--default"] {
        success(&invoke_cached(root.path(), &["ll", "main.mml", flag]));
        assert_eq!(cache_directories(root.path()), entries);
        assert_eq!(debug_times, times(), "{flag}");
    }
    assert!(ir(&root, HOST).contains("i32 43"));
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
    assert_eq!(record["optimization"].as_str(), Some("O3"));
    assert_eq!(debug_times, times());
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
    assert!(ir(&root, HOST).contains("i32 43"));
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
            .filter(|p| p.as_ref().unwrap().path().join("cache.toml").is_file())
            .count(),
        1
    );
    assert!(!root.path().join("build/ctfe").join(target).exists());
}

#[test]
fn override_const_check() {
    let source = r#"import std::ctfe;
func explain(n:i32) {
    var i=0;
    while i<n { std::ctfe::print!("item"); i+=1; }
}
export const func checked(n:i32)->i32
    check n > 0
    override {
        explain(2);
        if n==0 { std::ctfe::println!(" rejected"); return; }
    }
{ return n; }
// main.mml
import provider;
func main()->i32{const v=provider::checked(0);return v;}"#;
    let (_, output) = compile(source, HOST);
    verify_override(&output, "itemitem rejected");
    let (_, ok) = compile(&source.replace("checked(0)", "checked(2)"), HOST);
    success(&ok);
    let (_, silent) = compile(
        &source
            .replace("explain(2);", "")
            .replace("checked(0)", "checked(-1)"),
        HOST,
    );
    verify_override(&silent, "");
}

fn verify_override(output: &Output, expected: &str) {
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !output.status.success()
            && text.contains("main.mml:")
            && text.contains(expected)
            && !text.contains("precondition returned false")
            && !text.contains("worker exited")
            && !text.contains("internal compiler error")
            && !text.contains("__mlc_macro_diagnostic"),
        "{text}"
    );
}

#[test]
fn override_imported_macro_reports_the_caller() {
    let (_, output) = compile(
        r#"import std::meta;
import std::ctfe;
export macro func positive!(n:i32)->i32 check n>0 override {std::ctfe::println!("cross file");} {return n;}
// main.mml
import provider;
func main()->i32{return provider::positive!(0);}"#,
        HOST,
    );
    verify_override(&output, "cross file");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("main.mml:2:25"),
        "{output:?}"
    );
}

#[test]
fn override_generic_pack_uses_the_instantiated_type() {
    let (_, output) = compile(
        r#"import std::ctfe;
import std::meta;
macro func<T> first!(values:std::meta::Pack<T>)->i32
    check values.count>1
    override {if size<T>()==4 {std::ctfe::println!("too short");}}
{return 0;}
func main()->i32{return first!<i32>(42);}"#,
        HOST,
    );
    verify_override(&output, "too short");
}

#[test]
fn override_macro_check() {
    let source = r#"import std::ctfe;
import std::meta;
macro func positive!(n:i32)->i32 check n>0 override {
    if n==0 { std::ctfe::println!("positive required"); }
} {return n;}
func main()->i32{return positive!(0);}"#;
    let (_, output) = compile(source, HOST);
    verify_override(&output, "positive required");
    let (_, ok) = compile(&source.replace("positive!(0)", "positive!(1)"), HOST);
    success(&ok);
}

#[test]
fn override_pre_binding_and_empty_handler() {
    let source = r#"export unit Plan {pub valid:bool;};
export const func parse(n:i32)->Plan{return Plan{n>0};}
// main.mml
import provider;
import std::ctfe;
import std::meta;
macro func positive!(n:i32)->i32 pre plan=provider::parse(n) check plan.valid
override {if !plan.valid {std::ctfe::println!("bad plan");}}
{return n;}
func main()->i32{return positive!(0);}"#;
    let (_, output) = compile(source, HOST);
    verify_override(&output, "bad plan");
    let (_, silent) = compile(
        "export const func f()->i32 check false override {} {return 1;}\n// main.mml\nimport provider;func main()->i32{const v=provider::f();return v;}",
        HOST,
    );
    verify_override(&silent, "");
}

#[test]
fn const_function_precondition_runs_with_the_actual_ctfe_argument() {
    let source = "func identity(n:i32)->i32{return n;} export const func checked(n:i32)->i32 pre value = identity(n) check value>0 {return value;} // main.mml\nimport provider;\nfunc main()->i32{const value=provider::checked(7);return value;}";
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
    let source = "export const func pick(x:bool)->bool{return x;}\n// main.mml\nimport provider;\nfunc main(){const result=provider::pick(!false);}";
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
        "export enum Status(i32){On(42),Off(17)}; export const func read(status:Status)->i32{return status.value();} // main.mml\nimport provider;\nfunc main()->i32{const result=provider::read(provider::Status::On);return result;}",
        HOST,
    );
    success(&output);
    assert!(ir(&root, HOST).contains("store i32 42"));
}

#[test]
fn specialization_does_not_reserve_a_source_function_name() {
    let (root, output) = compile(
        r#"func __mlc_ctfe_value()->i32{return 42;}
export const func<T> read()->i32{return __mlc_ctfe_value();}
// main.mml
import provider;
func main()->i32{const result=provider::read<i32>();return result;}"#,
        HOST,
    );
    success(&output);
    assert!(ir(&root, HOST).contains("store i32 42,"));
}

#[test]
fn specialization_preserves_nested_type_and_constant_arguments() {
    let (root, output) = compile(
        r#"export unit Box<T>{pub value:T;};
export const func<T, const N:u64> bytes()->u64{return size<T>()+N;}
// main.mml
import provider;
func main()->i32{
    const a=provider::bytes<[provider::Box<[i32:2]>:3],(10+8)>();
    const b=provider::bytes<[provider::Box<[i32:2]>:3],9>();
    const c=provider::bytes<[provider::Box<[i32:4]>:3],9>();
    return cast<i32>(a+b+c);
}"#,
        HOST,
    );
    success(&output);
    let text = ir(&root, HOST);
    for expected in [42, 33, 57] {
        assert!(text.contains(&format!("store i64 {expected},")), "{text}");
    }
    assert_eq!(cache_directories(root.path()).len(), 3);
}

#[test]
fn const_function_accepts_generic_constants_in_worker() {
    let (root, output) = compile(
        r#"
        export unit<const N:u64> Buffer{pub data:[i32:N];};
        export const func<const N:u64> get()->u64{return N;}
        export const func<const N:u64> buffer()->Buffer<N>{var values:[i32:N]=[8];return Buffer<N>{values};}
        // main.mml
import provider;
func main()->i32{const v=provider::get<8>();const w=provider::buffer<2>();return cast<i32>(v)+w.data[0];}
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
        r#"export const func add(a:i32,b:i32)->i32{return a+b;}
export const func divide(a:i32,b:i32)->i32{return a/b;}
export const func remainder(a:i32,b:i32)->i32{return a%b;}
// main.mml
import provider;
func main()->i32{
    const z=provider::remainder((-2147483647-1),-1);
    const w=provider::divide((-2147483647-1),-1);
    const x=provider::add(2147483647,1);
    const y=provider::divide(1,0);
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
