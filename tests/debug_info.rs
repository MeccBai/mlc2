#![cfg(windows)]
mod support;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
const SOURCE: &str = "import std;\nfunc<T> id(x:T)->T{return x;}\nfunc value()->i32{return 3;}\nfunc add(a:i32,b:i32)->i32{return a+b;}\nfunc main()->i32{\nvar a=id(1);\nvar b=id(1.5);\nvar c=a | add(value());\nstd::println!(\"{}\",c);\nreturn c-4+flow();\n}\nfunc flow()->i32{\nvar x=0;\nwhile(x<2){x=x+1;}\nfor i in std::range(cast<u64>(0),cast<u64>(2)){x=x+cast<i32>(i);}\nif(x==3){return 0;}\nreturn 1;\n}\n";
fn invoke(root: &Path, args: &[&str]) -> Output {
    let output = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root)
        .args(args)
        .env("MLC", support::library())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}
fn fixture() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("main.mml"), SOURCE).unwrap();
    fs::write(root.path().join("config.toml"), "").unwrap();
    root
}
fn debug_id(line: &str) -> &str {
    line.rsplit("!dbg !").next().unwrap().trim()
}
#[test]
fn line_tables_share_generic_sources_hide_macros_and_mark_pipeline_calls() {
    let root = fixture();
    invoke(
        root.path(),
        &[
            "ll",
            "main.mml",
            "--debug",
            "--config",
            "config.toml",
            "-o",
            "ir",
        ],
    );
    let ir = fs::read_to_string(root.path().join(format!(
        "ir/ll/debug/{}/main.ll",
        mlc_manifest::Target::default().triplet()
    )))
    .unwrap();
    assert!(ir.contains("DICompileUnit"));
    assert!(ir.contains("line: 8,"));
    let normal = ir
        .lines()
        .find(|line| line.contains("call i32 @\"main::value\""))
        .unwrap();
    let pipe = ir
        .lines()
        .find(|line| line.contains("call i32 @\"main::main::__mlc_step_over_"))
        .unwrap();
    let normal_id = debug_id(normal);
    let pipe_id = debug_id(pipe);
    assert!(ir.contains(&format!("!{normal_id} = !DILocation(line: 8,")));
    assert!(ir.contains(&format!("!{pipe_id} = !DILocation(line: 15728639,")));
    let supplementary = fs::read_to_string(root.path().join(format!(
        "ir/ll/debug/{}/__mlc_instances.ll",
        mlc_manifest::Target::default().triplet()
    )))
    .unwrap();
    assert_eq!(
        supplementary
            .matches("!DISubprogram(name: \"main::id\"")
            .count(),
        1
    );
    assert!(supplementary.contains("!mlc.generic.templates"));
    assert!(supplementary.contains("linkageName: \"main::id<i32>\""));
    assert!(supplementary.contains("linkageName: \"main::id<f64>\""));
    assert_eq!(
        supplementary
            .lines()
            .filter(
                |line| line.contains("linkageName: \"main::id<") && line.contains("declaration: !")
            )
            .count(),
        2
    );
    assert!(
        !supplementary
            .lines()
            .any(|line| line.contains("DISubprogram") && line.contains("__mlc_macro_"))
    );
    assert!(supplementary.lines().any(|line| line.starts_with("define ")
        && line.contains("main::id<i32>")
        && line.contains("!dbg")));
    assert!(ir.contains("noinline optnone \"disable-tail-calls\"=\"true\""));
    invoke(
        root.path(),
        &[
            "ll",
            "main.mml",
            "--release",
            "--config",
            "config.toml",
            "-o",
            "release",
        ],
    );
    assert!(
        !fs::read_to_string(root.path().join(format!(
            "release/ll/release/{}/main.ll",
            mlc_manifest::Target::default().triplet()
        )))
        .unwrap()
        .contains("!dbg")
    );
}
#[test]
fn debug_and_release_are_mutually_exclusive() {
    let root = fixture();
    let result = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root.path())
        .args(["ll", "main.mml", "--debug", "--release"])
        .output()
        .unwrap();
    assert!(!result.status.success());
}
#[test]
#[ignore = "Requires bundled lld-link and MSVC/UCRT libraries"]
fn project_mode_pdb_and_cache_are_consistent() {
    let root = fixture();
    fs::write(root.path().join("Project.toml"), "[Project]\nName='debug-test'\nVersion='1'\nOutputDir='build'\nMode='release'\n[[Project.Targets]]\nName='app'\nEntry='main.mml'\nType='bin'\nMode='debug'\nRequires=[{Name='std',Version='Latest',Type='Source'}]\n").unwrap();
    invoke(root.path(), &["build", "app", "--config", "config.toml"]);
    let pdb = root.path().join("build/debug/app.pdb");
    let executable = root.path().join("build/debug/app.exe");
    let pdb_bytes = fs::read(&pdb).unwrap();
    assert!(pdb_bytes.starts_with(b"Microsoft C/C++ MSF 7.00"));
    assert!(
        pdb_bytes
            .windows(4)
            .any(|bytes| u32::from_le_bytes(bytes.try_into().unwrap()) & 0x00ff_ffff == 0xf00f00),
        "NeverStepInto must survive LLVM object emission and PDB linking"
    );
    let run = Command::new(&executable).output().unwrap();
    assert!(run.status.success());
    assert_eq!(
        String::from_utf8(run.stdout).unwrap().replace("\r\n", "\n"),
        "4\n"
    );
    let modified = fs::metadata(&executable).unwrap().modified().unwrap();
    invoke(root.path(), &["build", "app", "--config", "config.toml"]);
    assert_eq!(
        modified,
        fs::metadata(&executable).unwrap().modified().unwrap()
    );
    fs::remove_file(&pdb).unwrap();
    invoke(root.path(), &["build", "app", "--config", "config.toml"]);
    assert!(pdb.is_file());
    invoke(
        root.path(),
        &[
            "build",
            "app",
            "--release",
            "--config",
            "config.toml",
            "-o",
            "release",
        ],
    );
    assert!(!root.path().join("release/release/app.pdb").exists());
}

#[test]
#[ignore = "Requires Scoop LLDB, bundled linker and MSVC/UCRT libraries"]
fn lldb_steps_into_shared_generic_sources_and_skips_pipeline_stages() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("config.toml"), "").unwrap();
    fs::write(root.path().join("main.mml"), "import std; func<T> id(x:T)->T {\n    return x;\n}\nfunc value()->i32 { return 3; }\nfunc add(a:i32,b:i32)->i32 { return a+b; }\nfunc main()->i32 {\n    var a=id(1);\n    var b=id(1.5);\n    var c=a | add(value());\n    var d=add(c,0);\n    std::println!(\"{}\",d);\n    return d-4;\n}\n").unwrap();
    invoke(
        root.path(),
        &[
            "build",
            "main.mml",
            "--debug",
            "--config",
            "config.toml",
            "-o",
            "build",
        ],
    );
    let mut command = Command::new("lldb");
    command.current_dir(root.path()).arg("--batch");
    for action in [
        "breakpoint set --file main.mml --line 7",
        "run",
        "step",
        "thread backtrace",
        "finish",
        "next",
        "step",
        "thread backtrace",
        "finish",
        "next",
        "step",
        "thread backtrace",
        "finish",
        "step",
        "thread backtrace",
        "step",
        "thread backtrace",
        "finish",
        "next",
        "step",
        "thread backtrace",
        "continue",
    ] {
        command.args(["-o", action]);
    }
    let output = command.arg("build/debug/main.exe").output().unwrap();
    let log = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success(), "{log}");
    assert!(log.contains("main::id<i32>(x=1) at main.mml:2"), "{log}");
    assert!(log.contains("main::id<f64>(x=1.5) at main.mml:2"), "{log}");
    assert!(log.contains("main::value at main.mml:4"), "{log}");
    // Only the final direct add is entered; the preceding pipeline add is skipped.
    let stops: Vec<_> = log.split("(lldb) step").collect();
    assert!(stops[4].contains("main::main at main.mml:10"), "{log}");
    assert!(!stops[4].contains("main::add"), "{log}");
    assert!(
        stops[5]
            .lines()
            .any(|line| line.contains("main::add(") && line.contains(" at main.mml:5")),
        "{log}"
    );
    assert!(stops[6].contains("main::main at main.mml:12"), "{log}");
    assert!(!stops[6].contains("__mlc_macro_"), "{log}");
    assert!(log.contains("exited with status = 0"), "{log}");
}

#[test]
#[ignore = "Requires bundled linker and MSVC/UCRT libraries"]
fn debug_forwarding_preserves_indirect_aggregate_void_and_variadic_calls() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("config.toml"), "").unwrap();
    fs::write(
        root.path().join("main.mml"),
        r#"
import std;
import c_std::io;
unit Pair {pub x:i32; pub y:i32; pub z:i32;}
func identity(p:Pair)->Pair {return p;}
func twice(x:i32)->i32 {return x*2;}
func consume(x:i32) {}
#[unsafe]# func main()->i32 {
    val callback=function_get(twice);
    var a={callback,3} | function_call;
    var p=Pair{a,4,5} | identity;
    a | consume;
    const_c_str("%d\n") | c_std::io::printf(p.x+p.y+p.z);
    return p.x+p.y+p.z-15;
}
"#,
    )
    .unwrap();
    for mode in ["--debug", "--release"] {
        invoke(
            root.path(),
            &[
                "build",
                "main.mml",
                mode,
                "--config",
                "config.toml",
                "-o",
                "build",
            ],
        );
        let run = Command::new(
            root.path()
                .join("build")
                .join(mode.trim_start_matches('-'))
                .join("main.exe"),
        )
        .output()
        .unwrap();
        assert!(run.status.success(), "{mode}: {:?}", run);
        assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "15");
    }
}

#[test]
fn four_modes_preserve_elir_arithmetic_and_report_debug_metadata() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("config.toml"), "").unwrap();
    fs::write(
        root.path().join("main.mml"),
        "func main()->i32 { var a=2+3; return a; }",
    )
    .unwrap();
    for (flag, optimized, debug) in [
        ("--default", false, false),
        ("--debug", false, true),
        ("--release", true, false),
        ("--rel-with-info", true, true),
    ] {
        invoke(
            root.path(),
            &[
                "ll",
                "main.mml",
                flag,
                "--config",
                "config.toml",
                "-o",
                "ir",
            ],
        );
        let ir = fs::read_to_string(
            root.path()
                .join("ir/ll")
                .join(flag.trim_start_matches('-'))
                .join(format!(
                    "{}/main.ll",
                    mlc_manifest::Target::default().triplet()
                )),
        )
        .unwrap();
        assert_eq!(ir.contains("!llvm.dbg.cu"), debug, "{flag}: {ir}");
        assert!(!ir.contains("llvm.sadd.with.overflow.i32"), "{flag}: {ir}");
        if debug {
            assert!(
                ir.contains(&format!("isOptimized: {optimized}")),
                "{flag}: {ir}"
            );
        }
    }
    invoke(
        root.path(),
        &["ll", "main.mml", "--config", "config.toml", "-o", "ir"],
    );
    let ir = fs::read_to_string(root.path().join(format!(
        "ir/ll/default/{}/main.ll",
        mlc_manifest::Target::default().triplet()
    )))
    .unwrap();
    assert!(
        !ir.contains("!dbg") && !ir.contains("llvm.sadd.with.overflow.i32"),
        "{ir}"
    );
}

#[test]
#[ignore = "Requires bundled linker and MSVC/UCRT libraries"]
fn all_four_modes_build_run_and_invalidate_object_cache() {
    let root = fixture();
    let mut previous = None;
    for (flag, debug) in [
        ("--default", false),
        ("--debug", true),
        ("--release", false),
        ("--rel-with-info", true),
    ] {
        let directory = flag.trim_start_matches('-');
        invoke(
            root.path(),
            &[
                "build",
                "main.mml",
                flag,
                "--config",
                "config.toml",
                "-o",
                directory,
            ],
        );
        assert_eq!(
            root.path()
                .join(directory)
                .join(directory)
                .join("main.pdb")
                .exists(),
            debug
        );
        let run = Command::new(root.path().join(directory).join(directory).join("main.exe"))
            .output()
            .unwrap();
        assert!(run.status.success(), "{flag}: {run:?}");
        assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "4");
        let object = root
            .path()
            .join(directory)
            .join("objects")
            .join(directory)
            .join(format!(
                "{}/main.sym",
                mlc_manifest::Target::default().triplet()
            ));
        let manifest = mlc_builder::artifacts::load(&object).unwrap();
        let key = manifest.manifest.config.build_key;
        assert_ne!(previous.as_ref(), Some(&key));
        previous = Some(key);
    }
}

const VARIABLE_SOURCE: &str = "unit Pair { pub x:i32; pub y:i32; }
func inspect(input:i32)->i32 {
    var local = input+1;
    anonymous {
        var inner = local+2;
        local = inner+1;
    }
    return local;
}
func main()->i32 {
    var pair = Pair{20,22};
    var items = [pair.x,pair.y];
    val address = @pair.x;
    var marker = inspect(items[0]);
    return marker-$address-4;
}
";

fn variable_fixture() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("main.mml"), VARIABLE_SOURCE).unwrap();
    fs::write(root.path().join("config.toml"), "").unwrap();
    root
}

#[test]
fn debug_ir_describes_parameters_locals_and_source_types() {
    let root = variable_fixture();
    invoke(
        root.path(),
        &["ll", "main.mml", "--debug", "--config", "config.toml"],
    );
    let ir = fs::read_to_string(root.path().join(format!(
        "build/ll/debug/{}/main.ll",
        mlc_manifest::Target::default().triplet()
    )))
    .unwrap();

    assert!(ir.contains("emissionKind: FullDebug"), "{ir}");
    for name in ["input", "local", "inner", "pair", "items", "address"] {
        assert!(
            ir.contains(&format!("!DILocalVariable(name: \"{name}\"")),
            "{name} is missing from debug metadata:\n{ir}"
        );
    }
    let parameter = ir
        .lines()
        .find(|line| line.contains("!DILocalVariable(name: \"input\""))
        .unwrap();
    assert!(parameter.contains("arg: 1"), "{parameter}");
    assert!(
        ir.contains("#dbg_declare(") || ir.contains("llvm.dbg.declare"),
        "{ir}"
    );
    assert!(ir.contains("!DILexicalBlock("), "{ir}");
    for tag in [
        "DW_TAG_array_type",
        "DW_TAG_structure_type",
        "DW_TAG_member",
    ] {
        assert!(ir.contains(tag), "{tag} is missing:\n{ir}");
    }
    assert!(
        ir.contains("DW_TAG_pointer_type") || ir.contains("DW_TAG_reference_type"),
        "{ir}"
    );
}

#[test]
#[ignore = "Requires Scoop LLDB, bundled linker and MSVC/UCRT libraries"]
fn lldb_reads_source_variables_in_the_callee_and_caller() {
    let root = variable_fixture();
    invoke(
        root.path(),
        &["build", "main.mml", "--debug", "--config", "config.toml"],
    );
    let mut command = Command::new("lldb");
    command.current_dir(root.path()).arg("--batch");
    for action in [
        "breakpoint set --file main.mml --line 3",
        "breakpoint set --file main.mml --line 6",
        "breakpoint set --file main.mml --line 8",
        "run",
        "frame variable",
        "continue",
        "thread backtrace",
        "frame variable input local inner",
        "frame select 1",
        "frame variable pair items address",
        "continue",
        "frame variable",
        "continue",
    ] {
        command.args(["-o", action]);
    }
    let output = command.arg("build/debug/main.exe").output().unwrap();
    let log = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success(), "{log}");
    for expected in [
        "main::inspect",
        "main::main",
        "input = 20",
        "local = 21",
        "inner = 23",
        "x = 20",
        "y = 22",
        "[0] = 20",
        "[1] = 22",
        "address = ",
        "exited with status = 0",
    ] {
        assert!(log.contains(expected), "missing {expected}:\n{log}");
    }
    let normalized = log.replace("\r\n", "\n");
    let mut snapshots = normalized.split("(lldb) frame variable\n").skip(1);
    let mut variables = || snapshots.next().unwrap().split("(lldb)").next().unwrap();
    let before_initializer = variables();
    assert!(before_initializer.contains("input = 20"), "{log}");
    assert!(!before_initializer.contains("local = "), "{log}");
    let after_block = variables();
    assert!(after_block.contains("local = 24"), "{log}");
    assert!(!after_block.contains("inner = "), "{log}");
}

#[test]
fn debug_info_skips_macro_bound_methods() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("main.mml"),
        "import std::meta;\nunit Item {pub x:i32;}\nmacro<T> func generated!($self)->i32{return 7;}\nimpl Item { pub func value($self)->i32=generated!<Item>(); }\nfunc main()->i32{var item=Item{5};return item.value()-7;}\n",
    )
    .unwrap();
    fs::write(root.path().join("config.toml"), "").unwrap();
    invoke(
        root.path(),
        &["ll", "main.mml", "--debug", "--config", "config.toml"],
    );
    let directory = root.path().join(format!(
        "build/ll/debug/{}",
        mlc_manifest::Target::default().triplet()
    ));
    let ir = fs::read_to_string(directory.join("main.ll")).unwrap();
    let call = ir
        .lines()
        .find(|line| line.contains("call i32 @\"main::main::__mlc_step_over_"))
        .unwrap_or_else(|| panic!("missing stepping wrapper:\n{ir}"));
    assert!(
        ir.contains(&format!(
            "!{} = !DILocation(line: 15728639,",
            debug_id(call)
        )),
        "{ir}"
    );
    let files = fs::read_dir(directory).unwrap().map(Result::unwrap);
    for file in files.filter(|file| file.path().extension().is_some_and(|ext| ext == "ll")) {
        let ir = fs::read_to_string(file.path()).unwrap();
        assert!(
            !ir.lines()
                .any(|line| line.contains("DISubprogram") && line.contains("Item::value")),
            "{ir}"
        );
    }
}

fn union_fixture() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("config.toml"), "").unwrap();
    fs::write(
        root.path().join("main.mml"),
        "unit Pair { pub x:i64; pub y:i32; }\nunion Choice = i32 | Pair;\nfunc main()->i32 {\n    var choice = Choice{42};\n    choice = Choice{Pair{99,7}};\n    return 0;\n}\n",
    ).unwrap();
    root
}

#[test]
fn debug_ir_uses_the_union_payload_alignment() {
    let root = union_fixture();
    invoke(
        root.path(),
        &["ll", "main.mml", "--debug", "--config", "config.toml"],
    );
    let ir = fs::read_to_string(root.path().join(format!(
        "build/ll/debug/{}/main.ll",
        mlc_manifest::Target::default().triplet()
    )))
    .unwrap();
    assert!(ir.contains("DW_TAG_union_type"), "{ir}");
    let payload = ir
        .lines()
        .find(|line| line.contains("name: \"__mlc_payload\""))
        .unwrap();
    assert!(payload.contains("offset: 64"), "{payload}");
    assert!(ir.contains("name: \"__mlc_variant_1_693332\""), "{ir}");
}

#[test]
#[ignore = "Requires Scoop LLDB with Python, bundled linker and MSVC/UCRT libraries"]
fn lldb_displays_only_the_active_union_variant() {
    let root = union_fixture();
    invoke(
        root.path(),
        &["build", "main.mml", "--debug", "--config", "config.toml"],
    );
    let formatters = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("debugger/mlc_lldb.py")
        .to_string_lossy()
        .replace('\\', "/");
    let output = Command::new("lldb")
        .current_dir(root.path())
        .args([
            "--batch",
            "-o",
            &format!("command script import \"{formatters}\""),
            "-o",
            "breakpoint set --file main.mml --line 5",
            "-o",
            "breakpoint set --file main.mml --line 6",
            "-o",
            "run",
            "-o",
            "frame variable choice",
            "-o",
            "continue",
            "-o",
            "frame variable choice",
            "build/debug/main.exe",
        ])
        .output()
        .unwrap();
    let log = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success(), "{log}");
    let displays: Vec<_> = log
        .split("(lldb) frame variable choice")
        .skip(1)
        .map(|s| s.split("(lldb)").next().unwrap())
        .collect();
    assert_eq!(displays.len(), 2, "{log}");
    assert!(
        displays[0].contains("i32") && displays[0].contains("value = 42"),
        "{log}"
    );
    assert!(
        displays[1].contains("value = main::Pair {")
            && displays[1].contains("x = 99")
            && displays[1].contains("y = 7"),
        "{log}"
    );
    assert!(
        !displays[0].contains("Pair") && !displays[1].contains("value = 42"),
        "{log}"
    );
    assert!(!log.contains("__mlc_payload"), "{log}");
}

#[test]
fn long_generic_linkage_preserves_debug_names_and_links() {
    let root = fixture();
    let ty = "Payload".repeat(20);
    let source = format!(
        r#"
unit {ty} {{ pub n: i32; }}
unit<T> Holder {{ pub item: T; }}
func<T> id(x: T) -> T {{ return x; }}
func main() -> i32 {{
    val h = Holder<{ty}> {{ id<{ty}>({ty} {{42}}) }};
    return h.item.n - 42;
}}
"#
    );
    fs::write(root.path().join("main.mml"), source).unwrap();
    invoke(
        root.path(),
        &[
            "ll",
            "main.mml",
            "--debug",
            "--config",
            "config.toml",
            "-o",
            "ir",
        ],
    );
    let dir = root
        .path()
        .join("ir/ll/debug")
        .join(mlc_manifest::Target::default().triplet());
    let main = fs::read_to_string(dir.join("main.ll")).unwrap();
    let instances = fs::read_to_string(dir.join("__mlc_instances.ll")).unwrap();
    let full = format!("main::id<main::{ty}>");
    let short = main
        .lines()
        .find(|line| line.contains("call ") && line.contains("main::id<$"))
        .unwrap()
        .split('"')
        .find(|token| token.starts_with("main::id<"))
        .unwrap();
    assert!(main.contains("struct.main::Holder<$"));
    assert!(main.contains(&format!("struct.main::{ty}")));
    assert!(instances.contains(&format!("name: \"{full}\"")));
    assert!(instances.contains(&format!("linkageName: \"{short}\"")));
    invoke(
        root.path(),
        &["run", "main.mml", "--debug", "--config", "config.toml"],
    );
}
