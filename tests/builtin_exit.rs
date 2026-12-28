#![cfg(windows)]
mod support;
use std::{
    fs,
    process::{Command, Output},
};
fn invoke(source: &str) -> (tempfile::TempDir, Output) {
    invoke_with_args(source, &[])
}
fn invoke_with_args(source: &str, args: &[&str]) -> (tempfile::TempDir, Output) {
    // Macro expansion publishes different helpers to the shared std object.
    static COMPILER_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = COMPILER_LOCK.lock().unwrap();
    let root = tempfile::tempdir().unwrap();
    support::write_modules(root.path(), source);
    fs::write(root.path().join("config.toml"), "").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root.path())
        .env("MLC", support::library())
        .args(["run", "main.mml", "--config", "config.toml"])
        .args(args)
        .output()
        .unwrap();
    (root, result)
}
#[test]
fn project_builtin_module_uses_ordinary_functions() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("std")).unwrap();
    fs::write(root.path().join("std/builtin.mml"),
        "export func is_debug()->bool{return false;} export func abort()->i32{return 0;}"
    ).unwrap();
    fs::write(root.path().join("main.mml"),
        "import std::builtin;func main()->i32{if(std::builtin::is_debug()){return 1;}return std::builtin::abort();}"
    ).unwrap();
    fs::write(root.path().join("config.toml"), "").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root.path())
        .env("MLC", support::library())
        .args(["run", "main.mml", "--config", "config.toml"])
        .output().unwrap();
    assert!(result.status.success(), "{result:?}");
}

#[test]
fn builtin_termination_requires_import() {
    for call in ["abort()", r#"__panic("message","location")"#] {
        let (_, result) = invoke(&format!("func main(){{std::builtin::{call};}}"));
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(!result.status.success() && stderr.contains("error generated"), "{stderr}");
    }
}

#[test]
fn abort_reports_call_site_on_stderr() {
    let (_, result) = invoke("import std::builtin;func main(){\nstd::builtin::abort();\n}");
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(!result.status.success(), "{result:?}");
    assert!(
        stderr.contains("main.mml:2:") && stderr.contains(": abort"),
        "{result:?}"
    );
    assert!(!stderr.contains(r"\\?\"));
}
#[test]
fn stderr_macros_and_source_location_report_call_site() {
    let (_, result) = invoke(
        "import std;func main(){\nstd::eprint!(\"failed {} {} {{}} %\",42,\"中文\");\nstd::eprintln!(\" @ {}\",std::builtin::source_location());\n}",
    );
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(result.status.success(), "{result:?}");
    assert!(
        stderr.contains("main.mml:3:") && stderr.contains("failed 42 中文 {} %"),
        "{result:?}"
    );
    assert!(
        !String::from_utf8_lossy(&result.stdout).contains("failed 42"),
        "{result:?}"
    );
}

#[test]
fn format_plan_handles_adjacent_holes_and_escaped_utf8_literals() {
    let (_, result) = invoke(
        r#"import std;func main(){
            var text=std::format!("中{{{}{}}}尾{{}}",1,2);
            std::println!("{}",text);
            std::eprintln!("{{}}");
            std::print!("");
            std::println!("");
            std::eprint!("");
            var plain = std::format!("literal");
            std::print!("{}", plain);
        }"#,
    );
    assert!(result.status.success(), "{result:?}");
    assert!(
        String::from_utf8_lossy(&result.stdout).contains("literal"),
        "{result:?}"
    );
    assert!(
        !String::from_utf8_lossy(&result.stderr).contains("is never used"),
        "{result:?}"
    );
    assert!(
        String::from_utf8_lossy(&result.stdout).contains("中{12}尾{}"),
        "{result:?}"
    );
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .lines()
            .any(|line| line == "{}"),
        "{result:?}"
    );
}
#[test]
fn source_location_is_a_call_site_constant() {
    let (_, result) = invoke(
        "import std;func main(){\nconst first:str=std::builtin::source_location();\nconst second:str=std::builtin::source_location();\nstd::println!(\"{}|{}\",first,second);\n}",
    );
    let stdout = String::from_utf8_lossy(&result.stdout);
    assert!(result.status.success(), "{result:?}");
    assert!(stdout.contains("main.mml:2:"), "{result:?}");
    assert!(stdout.contains("main.mml:3:"), "{result:?}");
}

#[test]
fn source_location_survives_ctfe_and_stdio_streams_keep_their_newlines() {
    let (_, result) = invoke(
        "import std;\nexport const func location()->str { return std::builtin::source_location(); }\n// main.mml\nimport provider;\nimport std;func main(){const at=provider::location(); std::print!(\"out\"); std::eprint!(\"err\"); std::eprintln!(\" @ {}\",at);}",
    );
    assert!(result.status.success(), "{result:?}");
    let stdout = String::from_utf8_lossy(&result.stdout);
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stdout.ends_with("out"), "{result:?}");
    assert!(
        stderr.split_inclusive('\n').any(|line| {
            line.starts_with("err @ ")
                && line.ends_with('\n')
                && line
                    .trim_end_matches(['\r', '\n'])
                    .ends_with("provider.mml:2:44")
        }),
        "{result:?}"
    );
}
#[test]
fn abort_fails_ctfe_with_reason() {
    for statement in ["std::builtin::abort();"] {
        let source = format!(
            "import std::builtin;export const func bad()->i32{{\n{statement}\nreturn 1;}}// main.mml\nimport provider;\nfunc main(){{const value=provider::bad();}}"
        );
        let (_, result) = invoke(&source);
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(!result.status.success());
        assert!(
            stderr.contains("Compile-time evaluation") && stderr.contains("provider.mml:2:"),
            "{result:?}"
        );
    }
}

#[test]
fn eprintln_uses_custom_display_and_evaluates_arguments_once() {
    let (_, result) = invoke(
        "import std;import std::builtin;export unit Point{pub x:i32;};impl Point { api func format($self)->std::String{return std::format!(\"Point({})\",self->x);} } func next(p:$mut i32)->i32{$p+=1;return $p;}func main(){var counter=0;std::eprintln!(\"{} {} {}\",Point{7},next(@mut counter),true);}",
    );
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(result.status.success(), "{result:?}");
    assert!(stderr.contains("Point(7) 1 true"), "{result:?}");
}
#[test]
fn std_string_failures_use_the_builtin_during_ctfe() {
    let (_, result) = invoke(
        "import std;export const func bad()->i32{var text=std::String::with_capacity(u64::max());return 0;}// main.mml\nimport provider;\nfunc main(){const result=provider::bad();}",
    );
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(!result.status.success());
    assert!(
        stderr.contains("abort") && stderr.contains("base.mml:"),
        "{result:?}"
    );
    assert!(!stderr.contains("cannot call C functions"), "{result:?}");
}
#[test]
fn removed_panic_and_invalid_termination_are_rejected() {
    for statement in [
        "std::builtin::panic!();",
        "std::builtin::panic!(\"{} {}\",1);",
        "var value=std::builtin::abort();",
    ] {
        let (_, result) = invoke(&format!("import std::builtin;func main(){{{statement}}}"));
        assert!(!result.status.success());
        assert!(
            !String::from_utf8_lossy(&result.stderr).contains("internal compiler error"),
            "{result:?}"
        );
    }
}

#[test]
fn abort_stderr_ir_supports_windows_linux_and_macos() {
    for triplet in [
        "i686-pc-windows-msvc",
        "x86_64-pc-windows-msvc",
        "x86_64-unknown-linux-gnu",
        "aarch64-unknown-linux-gnu",
        "x86_64-apple-darwin",
        "aarch64-apple-darwin",
    ] {
        let root = tempfile::tempdir().unwrap();
        fs::write(
            root.path().join("main.mml"),
            "import std::builtin;func main(){std::builtin::abort();}",
        )
        .unwrap();
        fs::write(root.path().join("config.toml"), "").unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_mlc"))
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
        assert!(result.status.success(), "{triplet}: {result:?}");
        let ir = fs::read_to_string(
            root.path()
                .join("build/ll/default")
                .join(triplet)
                .join("main.ll"),
        )
        .unwrap();
        assert!(
            ir.contains(if triplet.contains("windows") {
                "@_write(i32"
            } else {
                "@write(i32"
            }),
            "{triplet}: {ir}"
        );
        mlc_builder::llvm::IrCompiler::init(triplet)
            .unwrap()
            .emit(ir, &root.path().join("main.obj"))
            .unwrap();
    }
}

#[test]
fn builtin_configuration_queries_support_aliases_and_const_evaluation() {
    let expected = match mlc_manifest::System::host() {
        mlc_manifest::System::Windows => 11,
        mlc_manifest::System::Linux => 22,
        mlc_manifest::System::Macos => 33,
    };
    let (_, result) = invoke(
        "import std;using debug=std::builtin::is_debug;using os=std::builtin::host_os;using System=std::builtin::System;export const func current()->System{return os();}// main.mml\nimport provider;\nimport std;using debug=std::builtin::is_debug;using System=std::builtin::System;func main()->i32{if(!debug()){return 1;}const system=provider::current();match(system){System::Windows=>{return 11;},System::Linux=>{return 22;},System::Macos=>{return 33;},}}",
    );
    assert_eq!(result.status.code(), Some(expected), "{result:?}");
}
#[test]
fn old_host_module_is_no_longer_provided() {
    let (_, result) = invoke("import std::host;func main(){}");
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("host"),
        "{result:?}"
    );
}

#[test]
fn run_preserves_exit_codes_and_reports_unsuccessful_execution() {
    for code in [0, 7, -1] {
        let (_, result) = invoke(&format!("func main()->i32{{return {code};}}"));
        assert_eq!(result.status.code(), Some(code), "{result:?}");
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert_eq!(
            stderr.contains("Program exited unsuccessfully"),
            code != 0,
            "{result:?}"
        );
        if code != 0 {
            assert!(stderr.contains(&format!("exit code {code}")), "{result:?}");
        }
    }
}
#[test]
fn abort_json_preserves_exit_code_reason_and_run_diagnostic() {
    let (_, result) = invoke_with_args(
        r#"import std::builtin;func main(){std::builtin::abort();}"#,
        &["--json"],
    );
    assert_eq!(result.status.code(), Some(-1));
    assert!(result.stderr.is_empty(), "{result:?}");
    let doc: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(doc["success"], false);
    assert_eq!(doc["exit_code"], -1);
    assert_eq!(doc["run"]["exit_code"], -1);
    assert!(
        doc["run"]["stderr"].as_str().unwrap().contains(": abort"),
        "{doc}"
    );
    assert!(
        doc["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["message"]
                .as_str()
                .is_some_and(|s| s.contains("Program exited unsuccessfully with exit code -1"))),
        "{doc}"
    );
}
#[test]
fn debug_vec_accessors_abort_on_invalid_index() {
    for access in [
        "values.set(index,1);",
        "var iter=values.iter();iter.get_ref();",
        "var iter=values.iter_val();iter.get_value();",
        "var iter=values.iter_mut();iter.get_ref();",
        "var iter=values.iter_mut();iter.get_mut();",
        "values.push(0);var iter=values.iter_val();iter.get_value();iter.get_value();",
    ] {
        let (_, result) = invoke_with_args(
            &format!(
                "import std;func main(){{var values=std::Vec<i32>::new();const index:u64=0;{access}}}"
            ),
            &["--debug"],
        );
        assert_eq!(result.status.code(), Some(-1), "{access}: {result:?}");
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(stderr.contains(": abort"), "{access}: {result:?}");
        assert!(
            stderr.contains("Program exited unsuccessfully with exit code -1"),
            "{access}: {result:?}"
        );
    }
}

#[test]
fn numbered_literals_and_hashed_initializers_link_across_modules() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("config.toml"), "").unwrap();
    fs::write(root.path().join("dep.mml"), r#"global val text:str="module";export func greeting()->str{return text;}export func same()->str{return "same";}export func different()->str{return "different";}"#).unwrap();
    fs::write(root.path().join("main.mml"), r#"import std;import dep;global val text:str="same";func same()->str{return "same";}func main(){std::println!("{} {} {} {} {}",text,same(),dep::same(),dep::different(),dep::greeting());}"#).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root.path())
        .env("MLC", support::library())
        .args(["run", "main.mml", "--config", "config.toml"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert!(
        String::from_utf8_lossy(&result.stdout)
            .replace("\r\n", "\n")
            .ends_with("same same same different module\n"),
        "{result:?}"
    );
    let generated = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root.path())
        .env("MLC", support::library())
        .args(["ll", "main.mml", "--config", "config.toml"])
        .output()
        .unwrap();
    assert!(generated.status.success(), "{generated:?}");
    let directory = root
        .path()
        .join("build/ll/default")
        .join(mlc_manifest::Target::default().triplet());
    for module in ["main", "dep"] {
        let ir = fs::read_to_string(directory.join(format!("{module}.ll"))).unwrap();
        let names: Vec<_> = ir
            .lines()
            .filter(|line| line.contains("private unnamed_addr constant"))
            .map(|line| line.split('"').nth(1).unwrap())
            .collect();
        assert!(!names.is_empty(), "{ir}");
        for (id, name) in names.iter().enumerate() {
            assert_eq!(*name, format!(".mlc.str.{id}"));
        }
        assert!(
            ir.contains(&mlc_semantic::ast::symbol_name::SymbolName::module_initializer(
                module
            )),
            "{ir}"
        );
    }
}
