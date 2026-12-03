#![cfg(windows)]

mod support;

use std::{
    fs,
    process::{Command, Output},
};

const DUMP: &str = r#"
import std;
import std::fmt;
import std::meta;

macro<T> func dump!(self) {
    const name: str = std::meta::type_name<T>();
    std::print!("{}:{{", name);
    static for member in std::meta::members_of<T>() {
        const field_type = member.type;
        std::meta::assert(field_type, std::fmt::Display);
        const field_name = member.name;
        const field_text: str = std::meta::str(field_name);
        const round_trip = std::meta::name(field_text);
        std::print!("{}:{}", field_text, self->std::meta::replace(round_trip));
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
fn exported_macro_unit_can_reuse_a_private_macro() {
    let module = format!("{DUMP}\nexport macro unit Able {{ pub func dump(self) = dump!(); }};");
    let (_, output) = compile_files(
        "import support_macros; import std; import std::fmt;
         unit Point: support_macros::Able { x:i32; };
         func main() { var point = Point{42}; point.dump(); }",
        &[("support_macros.m2", &module)],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn composed_macro_units_reject_duplicate_methods() {
    let (_, output) = compile(&format!(
        "{DUMP}
macro unit First {{ pub func dump(self) = dump!(); }};
macro unit Second {{ pub func dump(self) = dump!(); }};
unit Point: First && Second {{ x:i32; }};
func main() {{}}"
    ));
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(error.contains("Duplicate method dump"), "{error}");
}

#[test]
fn binds_dump_to_private_fields_and_expands_macro_unit() {
    let (root, output) = compile(&format!(
        r#"{DUMP}
unit Point {{ x:i32; y:i32; }};
unit Empty: DumpAble && OtherAble {{}};
unit Box<T> {{ value:T; }};
pub Point::func dump(self) = dump!<Point>();
pub Box<i32>::func dump(self) = dump!<Box<i32>>();
macro unit DumpAble {{
    func dump(self) = dump!();
}};
macro unit OtherAble {{
    pub func other(self) = dump!();
}};
pub Empty::func show(self) {{ self->dump(); }}
func main() {{
    var point = Point{{1,2}};
    point.dump();
    var empty = Empty{{}};
    empty.show();
    empty.other();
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

#[test]
fn misspelled_reflection_path_reports_the_missing_function() {
    let dump = DUMP.replace("std::meta::members_of", "std::relfect::members_of");
    let (_, output) = compile(&format!(
        "{dump} unit Point {{ x:i32; }}; pub Point::func dump(self) = dump!<Point>(); func main() {{}}"
    ));
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Reflection function not found: std::relfect::members_of"),
        "{stderr}"
    );
}

#[test]
fn assert_reports_the_argument_type_instead_of_requiring_a_spelling() {
    let dump = DUMP.replace("std::meta::assert(field_type,", "std::meta::assert(member,");
    let (_, output) = compile(&format!(
        "{dump} unit Point {{ x:i32; }}; pub Point::func dump(self) = dump!<Point>(); func main() {{}}"
    ));
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("expected std::meta::Type, found std::meta::Arg"),
        "{stderr}"
    );
}
