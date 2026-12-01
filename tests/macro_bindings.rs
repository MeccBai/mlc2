#![cfg(windows)]

mod support;

use std::{
    fs,
    process::{Command, Output},
};

const DUMP: &str = r#"
import std;
import std::fmt;
import std::macro;

macro<T> func dump!(self) {
    const name = std::macro::str(std::macro::type_name<T>());
    std::print!("{}:{{", name);
    macro for member in std::macro::members_of<T>() {
        std::macro::assert(member, std::fmt::Display);
        std::print!("{}:{}", std::macro::str(member), self->std::macro::replace(member));
    }
    std::print!("}}");
}
"#;

fn compile(source: &str) -> (tempfile::TempDir, Output) {
    compile_files(source, &[])
}

fn compile_files(source: &str, files: &[(&str, &str)]) -> (tempfile::TempDir, Output) {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("main.m2"), source).unwrap();
    for (name, source) in files {
        fs::write(root.path().join(name), source).unwrap();
    }
    fs::write(root.path().join("config.toml"), "").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root.path())
        .args(["ll", "main.m2", "--config", "config.toml"])
        .env("MLC", support::library())
        .output()
        .unwrap();
    (root, output)
}

#[test]
fn binds_an_imported_macro_to_the_callers_type() {
    let exported = DUMP.replace("macro<T>", "export macro<T>");
    let (_, output) = compile_files(
        "import support_macros; import std; import std::fmt;
         unit Point { x:i32; };
         pub Point::func dump(self) = support_macros::dump!<Point>();
         func main() { var point = Point{42}; point.dump(); }",
        &[("support_macros.m2", &exported)],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn binds_dump_to_private_fields_and_expands_macro_unit() {
    let (root, output) = compile(&format!(
        r#"{DUMP}
unit Point {{ x:i32; y:i32; }};
unit Empty {{}};
unit Box<T> {{ value:T; }};
pub Point::func dump(self) = dump!<Point>();
macro unit DumpAble {{
    func dump(self) = dump!<Empty>();
    pub func dump(self) = dump!<Box<i32>>();
}};
pub Empty::func show(self) {{ self->dump(); }}
func main() {{
    var point = Point{{1,2}};
    point.dump();
    var empty = Empty{{}};
    empty.show();
    var box = Box<i32>{{3}};
    box.dump();
}}
"#
    ));
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let ir = fs::read_to_string(
        root.path()
            .join("build/ll/default")
            .join(mlc_manifest::Target::default().triplet())
            .join("main.ll"),
    )
    .unwrap();
    for name in ["Point", "Empty", "Box<i32>", "::dump"] {
        assert!(ir.contains(name), "missing {name}");
    }
}

#[test]
fn rejects_fields_that_do_not_satisfy_the_constraint() {
    let (_, output) = compile(&format!(
        r#"{DUMP}
unit Hidden {{}};
unit Point {{ field: Hidden; }};
Point::func dump(self) = dump!<Point>();
func main() {{}}
"#
    ));
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(
        error.contains("Macro field field") && error.contains("std::fmt::Display"),
        "{error}"
    );
}

#[test]
fn type_bound_macro_requires_a_matching_interface_binding() {
    for (source, message) in [
        (
            "unit Point {}; unit Other {}; Point::func dump(self) = dump!<Other>(); func main() {}",
            "owner must match",
        ),
        (
            "unit Point {}; func main() { dump!(); }",
            "requires an interface binding",
        ),
    ] {
        let (_, output) = compile(&format!("{DUMP}\n{source}"));
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success());
        assert!(error.contains(message), "{error}");
    }
}
