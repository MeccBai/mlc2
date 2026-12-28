#![cfg(windows)]

mod support;
#[path = "macro_bindings/requirements.rs"]
mod requirements;

#[test]
fn auto_call_formats_values_and_references_with_at_most_one_dereference() {
    let source = r#"
import std;
import std::fmt;
import std::meta;
import std::reflect;
unit Sample { value:$i32; }
impl Sample {
    func new(value:$i32)->Sample { return Sample{value}; }
}
macro<T> func verify!($self) -> std::String {
    static for member in std::meta::members_of<T>() {
        static if std::meta::require_check(member.type, std::fmt::Display) {
            std::meta::panic!("strict checking accepted a reference");
        }
        static if std::meta::require_ref_check(member.type, std::fmt::Display) {
            return std::meta::auto_call(member, format);
        } else { std::meta::panic!("one-level reference rejected"); }
    }
}
impl Sample {
    pub func verify($self) -> std::String = verify!<Sample>();
    pub func format($self) -> std::String = std::reflect::format!<Sample>();
}
func main() {
    var n = 42;
    var r = @n;
    var sample = Sample::new(r);
    var text = sample.verify();
    std::println!("{} {} {}", n, r, text.view());
}
"#;
    let (_, result) = compile(source);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let (_, result) = compile(&source.replace("n, r, text.view()", "n, @r, text.view()"));
    assert!(!result.status.success(), "{result:?}");
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("does not satisfy generic requirement"),
        "{result:?}"
    );
}

#[test]
fn imported_println_can_format_a_callers_public_non_exported_type() {
    let (_, output) = compile(
        r#"
import std;
import std::reflect;
unit Point { x:i32; y:i32; }
impl Point {
    func new(x:i32,y:i32)->Point { return Point{x,y}; }
    pub func format($self) -> std::String = std::reflect::format!<Point>();
}
func main() -> i32 {
    var point = Point::new(1,2);
    std::println!("{}", point);
    return 0;
}
"#,
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

use std::{
    fs,
    process::{Command, Output},
};

const DUMP: &str = r#"
import std;
import std::fmt;
import std::meta;

macro<T> func dump!($self) {
    const name: str = std::meta::type_name<T>();
    std::print!("{}:{{", name);
    static for member in std::meta::members_of<T>() {
        const field_type = member.type;
        std::meta::assert(std::meta::require_check(field_type, std::fmt::Display));
        const field_name = member.name;
        const field_text: str = std::meta::str(field_name);
        const round_trip = std::meta::name(field_text);
        std::print!("{}:{}", field_text, self->std::meta::replace(round_trip));
    }
    std::print!("}}");
}
"#;

#[test]
fn meta_type_predicates_select_static_branches() {
    let (_, output) = compile(
        r#"
import std;
import std::meta;
unit Sample { r:$i32; }
enum Color { Red, Blue }
union Choice = i32 | bool;
using Number = i32;
macro<T> func verify!($self) {
    static if std::meta::is_unit<T>() {
        static for member in std::meta::members_of<T>() {
            std::meta::assert(std::meta::is_ref(member.type));
        }
    } else { std::meta::panic!("expected unit"); }
    std::meta::assert(std::meta::is_enum<Color>());
    std::meta::assert(std::meta::is_union<Choice>());
    std::meta::assert(std::meta::is_union<std::Option<i32>>());
    std::meta::assert(std::meta::is_base<Number>());
    std::meta::assert(std::meta::is_func<func(i32) -> i32>());
    static if std::meta::is_unit<Choice>() { std::meta::panic!("unexpected unit"); }
}
impl Sample {
    pub func verify($self) = verify!<Sample>();
}
func main() {}
"#,
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn compile(source: &str) -> (tempfile::TempDir, Output) {
    compile_files(source, &[])
}

fn compile_files(source: &str, files: &[(&str, &str)]) -> (tempfile::TempDir, Output) {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("main.mml"), source).unwrap();
    for (name, source) in files {
        fs::write(root.path().join(name), source).unwrap();
    }
    fs::write(root.path().join("config.toml"), "").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root.path())
        .args(["ll", "main.mml", "--config", "config.toml"])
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
         unit Point { x:i32; }
         impl Point {
             func new(x:i32)->Point { return Point{x}; }
             pub func dump($self) = support_macros::dump!<Point>();
         }
         func main() { var point = Point::new(42); point.dump(); }",
        &[("support_macros.mml", &exported)],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn type_bound_macros_cannot_derive_for_imported_types() {
    for binding in [
        "impl foreign::Point { pub func dump($self) = dump!<foreign::Point>(); }",
        "using Alias=foreign::Point; impl Alias { pub func dump($self) = dump!<Alias>(); }",
    ] {
        let (_, output) = compile_files(
            &format!("import foreign;\n{DUMP}\n{binding}\nfunc main() {{}}"),
            &[("foreign.mml", "export unit Point { x:i32; }")],
        );
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success());
        assert!(
            error.contains("can only derive for a type defined in the current module")
                && error.contains("foreign::Point"),
            "{error}"
        );
    }
}

#[test]
fn exported_macro_unit_can_reuse_a_private_macro() {
    let module = format!("{DUMP}\nexport macro unit Able {{ pub func dump($self) = dump!(); }}");
    let (_, output) = compile_files(
        "import support_macros; import std; import std::fmt;
         unit Point: support_macros::Able { x:i32; }
         impl Point {
             func new(x:i32)->Point { return Point{x}; }
         }
         func main() { var point = Point::new(42); point.dump(); }",
        &[("support_macros.mml", &module)],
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
macro unit First {{ pub func dump($self) = dump!(); }}
macro unit Second {{ pub func dump($self) = dump!(); }}
unit Point: First && Second {{ x:i32; }}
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
unit Point {{ x:i32; y:i32; }}
impl Point {{
    func new(x:i32,y:i32)->Point {{ return Point{{x,y}}; }}
}}
unit Empty: DumpAble && OtherAble {{}}
unit Box<T> {{ value:T; }}
impl Box<i32> {{
    func new(value:i32)->Box<i32> {{ return Box<i32>{{value}}; }}
}}
impl Point {{
    pub func dump($self) = dump!<Point>();
}}
impl Box<i32> {{
    pub func dump($self) = dump!<Box<i32>>();
}}
macro unit DumpAble {{
    func dump($self) = dump!();
}}
macro unit OtherAble {{
    pub func other($self) = dump!();
}}
impl Empty {{
    pub func show($self) {{ self->dump(); }}
}}
func main() {{
    var point = Point::new(1,2);
    point.dump();
    var empty = Empty{{}};
    empty.show();
    empty.other();
    var box = Box<i32>::new(3);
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
unit Hidden {{}}
unit Point {{ field: Hidden; }}
impl Point {{
    func dump($self) = dump!<Point>();
}}
func main() {{}}
"#
    ));
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(error.contains("std::meta::assert failed"), "{error}");
}

#[test]
fn interface_binding_distinguishes_receivers_from_function_generics() {
    for (signature, expected) in [
        ("dump(self)", "expected `$self`, found `self`"),
        ("dump($mut self)", "replace `$mut self` with `$self`"),
        ("dump()", "add `$self` as the first interface parameter"),
        ("<U> dump($self)", "expected 0 generic parameter(s), found 1"),
    ] {
        let (_, output) = compile(&format!(
            "{DUMP}\nunit Point {{}} impl Point {{ pub func {signature} = dump!<Point>(); }} func main() {{}}"
        ));
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success());
        assert!(error.contains("dump!") && error.contains(expected), "{error}");
    }
}

#[test]
fn type_bound_macro_requires_a_matching_interface_binding() {
    for (source, message) in [
        (
            "unit Point {} unit Other {} impl Point { func dump($self) = dump!<Other>(); } func main() {}",
            "owner must match",
        ),
        (
            "unit Point {} func main() { dump!(); }",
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
        "{dump} unit Point {{ x:i32; }} impl Point {{ pub func dump($self) = dump!<Point>(); }} func main() {{}}"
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
    let dump = DUMP.replace("require_check(field_type,", "require_check(member,");
    let (_, output) = compile(&format!(
        "{dump} unit Point {{ x:i32; }} impl Point {{ pub func dump($self) = dump!<Point>(); }} func main() {{}}"
    ));
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("expected std::meta::Type, found std::meta::Arg"),
        "{stderr}"
    );
}

#[test]
fn static_constraint_branches_only_report_the_selected_panic() {
    let source = r#"
import std;
import std::meta;
generic Number(T) = std::meta::is_integer(T);
unit Point { x:i32; }
impl Point {
    func new(x:i32)->Point { return Point{x}; }
}
using fields = std::meta::members_of;
macro<T> func verify!($self) {
    static for member in fields<T>() {
        const generic_value = Number;
        static if std::meta::require_check(member.type, generic_value) {} else { std::meta::panic!("unexpected {}", std::meta::str(member.name)); }
        static match (member.type) { Number => {} _ => { std::meta::panic!(); } }
    }
}
impl Point {
    pub func verify($self) = verify!<Point>();
}
func main(){var value=Point::new(1);value.verify();}
"#;
    let (_, result) = compile(source);
    assert!(result.status.success(), "{result:?}");
    let (_, result) = compile(&source.replace("is_integer", "is_float"));
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("unexpected x"),
        "{result:?}"
    );
    let (_, result) = compile(&source.replace(" _ => { std::meta::panic!(); }", ""));
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("static match requires a final _ arm"),
        "{result:?}"
    );
}

#[test]
fn reflected_argument_carries_its_declared_constraint() {
    let (_, result) = compile(
        r#"
import std;
import std::meta;
generic Number(T) = std::meta::is_integer(T);
unit Point<T:Number> { x:T; }
impl Point<i32> {
    func new(x:i32)->Point<i32> { return Point<i32>{x}; }
}
using fields = std::meta::members_of;
macro<T> func verify!($self) {
    static for member in fields<T>() {
        const requirement = member.require;
        std::meta::assert(std::meta::require_check(member.type, requirement));
        static if std::meta::require_check(member.type, requirement) {} else {
            std::meta::panic!("failed {}", std::meta::str(requirement.name));
        }
    }
}
impl Point<i32> {
    pub func verify($self) = verify!<Point<i32>>();
}
func main() {var p=Point<i32>::new(1);p.verify();}
"#,
    );
    assert!(result.status.success(), "{result:?}");
}

#[test]
fn constraint_containment_is_directional_and_understands_stronger_bounds() {
    let (_, result) = compile(
        r#"
import std::meta;
generic Weak(T) = std::meta::is_integer(T) && std::meta::min_bits(T, 16);
generic Strong(T) = std::meta::is_integer(T) && std::meta::min_bits(T, 32);
macro func test!(args:std::meta::Args) {
    const g = Strong;
    const implication: bool = std::meta::contain(g, Weak);
    static if std::meta::contain(g, Weak) {} else { std::meta::panic!("strong should imply weak"); }
    static if std::meta::contain(Weak, g) { std::meta::panic!("weak should not imply strong"); }
}
func main() { test!(); }
"#,
    );
    assert!(result.status.success(), "{result:?}");
}

#[test]
fn options_queries_and_checked_literal_insertion() {
    let source = r#"
import std::meta;
enum Color { Red, Blue }
unit Item { color: Color; }
union Choice<T> = T | Color;
macro<T> func test!($self) -> Color {
    const variants = std::meta::variants_of<Choice<i32>>();
    std::meta::assert(variants.count == 2);
    static for variant in variants {
        static if std::meta::is_base(variant) {} else {
            std::meta::assert(std::meta::is_enum(variant));
        }
    }
    var result = Color::Blue;
    static for field in std::meta::members_of<T>() {
        const options = std::meta::options_of(field.type);
        std::meta::assert(options.count == 2);
        static for option in options {
            const literal = option.literal;
            std::meta::assert(std::meta::value_check(option.type, literal));
            result = std::meta::replace(option.literal);
        }
    }
    return result;
}

impl Item {
    pub func test($self) -> Color = test!<Item>();
    func new(color:Color)->Item { return Item{color}; }
}
func main() { var item = Item::new(Color::Blue); item.test(); }
"#;
    let (_, result) = compile(source);
    assert!(result.status.success(), "{result:?}");
    let (_, result) = compile("import std::meta; func main(){var x=std::meta::insert<i8>(300);}");
    assert!(!result.status.success(), "{result:?}");
}

#[test]
fn macro_sequences_reject_indexing_even_at_zero() {
    for sequence in [
        "args",
        "std::meta::options_of<Color>()",
        "std::meta::variants_of<Choice>()",
    ] {
        let (_, output) = compile(&format!(
            r#"
import std::meta;
enum Color {{ Red, Blue }}
union Choice = i32 | bool;
macro func verify!(args:std::meta::Args) {{ const element = {sequence}[0]; }}
func main() {{ verify!(1); }}
"#
        ));
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success());
        assert!(
            error.contains("Macro sequences cannot be indexed; use static for"),
            "{sequence}: {error}"
        );
    }
}

#[test]
fn homogeneous_pack_inference_and_explicit_specialization() {
    let source = r#"
import std::meta;
generic Number(T) = std::meta::is_integer(T);
macro func<T:Number> sum!(args:std::meta::Pack<T>)->T {
    var result:T=0;
    static for arg in args {result+=arg;}
    return result;
}
macro func<T> same!(value:T)->T {return value;}
macro func<T> extra!(x:T,args:std::meta::Args)->T{return x;}
func main()->i32{return extra!<i32>(same!(sum!(1,2,3)),true,3)+sum!<i32>();}
"#;
    let (_, out) = compile(source);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    for call in [
        "sum!()",
        "sum!(1,true)",
        "sum!(1,2.0)",
        "sum!(1.0)",
        "sum!<i32>(true)",
    ] {
        let (_, out) = compile(&source.replace("sum!(1,2,3)", call));
        assert!(!out.status.success(), "{call}");
        assert!(
            !String::from_utf8_lossy(&out.stderr).contains("panicked"),
            "{out:?}"
        );
    }
}

#[test]
fn derived_generic_method_binds_its_own_pack() {
    let source = r#"
import std::meta;
unit Counter { pub n:i32; }
macro<T> func<U> first!($self,args:std::meta::Pack<U>)->U {
    static for arg in args {return arg;}
}
impl Counter {
    pub func<U> first($self,a:U,b:U)->U=first!<Counter>();
}
func main()->i32{var c=Counter{1};return c.first(1,2);}
"#;
    let (_, out) = compile(source);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn pack_declarations_and_bindings_reject_invalid_shapes() {
    for decl in [
        "macro func<T> bad!(xs:std::meta::Pack<T>,x:T){}",
        "macro func<T> bad!(xs:std::meta::Pack<T,T>){}",
        "macro func bad!(xs:std::meta::Pack){}",
        "macro<T> func<T> bad!($self){}",
        "macro<T> func<U> bad!($self,args:std::meta::Pack<U>){} impl A { pub func<U> bad($self,x:U,y:bool)=bad!<A>(); }",
    ] {
        let (_, out) = compile(&format!(
            "import std::meta; unit A {{}} {decl} func main(){{}}"
        ));
        assert!(!out.status.success(), "{decl}");
        assert!(
            !String::from_utf8_lossy(&out.stderr).contains("panicked"),
            "{out:?}"
        );
    }
}

#[test]
fn bound_macro_uses_definition_imports_and_private_helpers() {
    let provider = r#"import std::meta;
import helper;
func private_value()->i32 {return helper::number();}
export macro<T> func read!($self)->i32 {return private_value();}
"#;
    let source = r#"import provider;
unit Point {pub x:i32;}
impl Point {
    pub func read($self)->i32 = provider::read!<Point>();
}
func main()->i32 {val p=Point{0}; return p.read();}
"#;
    let (_, out) = compile_files(
        source,
        &[
            ("provider.mml", provider),
            ("helper.mml", "export func number()->i32{return 42;}"),
        ],
    );
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn reflected_dump_without_caller_fmt_reports_missing_display_at_invocation() {
    let source = r#"import std::reflect;
unit Point {pub x:i32;}
impl Point {
    pub func dump($self) = std::reflect::dump!<Point>();
}
func main(){val p=Point{1};p.dump();}
"#;
    let (_, good) = compile(source);
    assert!(good.status.success(), "{good:?}");
    let bad=source.replace("func main()", "unit Line {pub p:Point;}\nimpl Line { pub func dump($self) = std::reflect::dump!<Line>(); }\nfunc main()");
    let (_, out) = compile(&bad);
    let errors = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success()
            && errors.contains("main.mml:7:36")
            && errors.contains("assert failed")
            && !errors.contains("Unknown function"),
        "{errors}"
    );
}

#[test]
fn nested_macro_diagnostic_points_to_outer_call() {
    let source = "import provider;\nfunc main(){\n    provider::outer!();\n}\n";
    let provider =
        "import std::meta; macro func inner!(){missing();}\nexport macro func outer!(){inner!();}";
    let (_, out) = compile_files(source, &[("provider.mml", provider)]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("Unknown function") && err.contains("main.mml:3:5"),
        "{err}"
    );
}

#[test]
fn caller_imports_do_not_authorize_macro_body_names() {
    let provider =
        "import std::meta; export macro<T> func read!($self)->i32{return secret::read();}";
    let source = "import provider; import secret; unit P {pub x:i32;}\nimpl P { pub func read($self)->i32 = provider::read!<P>(); }\nfunc main(){}";
    let (_, out) = compile_files(
        source,
        &[
            ("provider.mml", provider),
            ("secret.mml", "export func read()->i32{return 1;}"),
        ],
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("Unknown function") && err.contains("main.mml:2:38"),
        "{err}"
    );
}

#[test]
fn nested_dump_accepts_display_from_binding_module() {
    let source = r#"import std;
import std::reflect;
unit Point {pub x:i32;pub y:i32;}
unit Line {pub start:Point;pub end:Point;}
impl Point {
    pub func format($self)->std::String = std::reflect::format!<Point>();
}
impl Line {
    pub func dump($self) = std::reflect::dump!<Line>();
}
func main(){val line=Line{Point{5,56},Point{19,232}};line.dump();}
"#;
    let (root, out) = compile(source);
    assert!(out.status.success(), "{out:?}");
    let run = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root.path())
        .args(["run", "main.mml", "--config", "config.toml"])
        .env("MLC", support::library())
        .output()
        .unwrap();
    assert!(
        run.status.success()
            && String::from_utf8_lossy(&run.stdout)
                .contains("Line:{ start:Point:{ x:5 y:56 } end:Point:{ x:19 y:232 } }"),
        "{run:?}"
    );
}

#[test]
fn signature_aliases_are_scoped_and_recursive() {
    let provider = r#"
import std::meta;
using Element = i32;
export macro<T> func read!($self,values:$[Element:2])->Element {return values[0][0];}
"#;
    let source = r#"
import provider;
using Number = i32;
using Element = i64;
unit Box<T> {pub item:T;}
impl Box<Number> {
    pub func read($self,values:$[Number:2])->Number = provider::read!<Box<i32>>();
}
func main(){}
"#;
    let files = [("provider.mml", provider)];
    let (_, out) = compile_files(source, &files);
    assert!(out.status.success(), "{out:?}");
    for bad in [
        source.replace("->Number", "->Element"),
        source.replace("$[Number:2]", "$mut [Number:2]"),
        source.replace("$[Number:2]", "$[Number:3]"),
        source.replace("Box<i32>", "Box<Element>"),
    ] {
        let (_, out) = compile_files(&bad, &files);
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("must match"),
            "{out:?}"
        );
    }
}

#[test]
fn reflect_format_accepts_inferred_using_in_separate_module() {
    let module = r#"import std;
import std::reflect;
using _ = std::String;
export unit Point {pub x:i32;pub y:i32;}
export unit Line {pub start:Point;pub end:Point;}
impl Point {
    api func format($self) -> String = std::reflect::format!<Point>();
    api func dump($self) = std::reflect::dump!<Point>();
}
impl Line {
    api func dump($self) = std::reflect::dump!<Line>();
}
"#;
    let (_, out) = compile_files(
        "import t; func main(){val p=t::Point{5,56};val line=t::Line{p,p};line.dump();}",
        &[("t.mml", module)],
    );
    assert!(out.status.success(), "{out:?}");
}
