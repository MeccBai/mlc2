use super::{compile, compile_files};

const GROUP: &str = r#"
macro unit Ops {
    pub func first($self) -> i32 = missing!();
    pub func second($self) -> i32 = missing!();
    func helper($self) = missing!();
}
"#;
const USE: &str = r#"
generic Both(T) = T:Ops;
unit Value { pub x:i32; }
impl Value {
    pub func first($self)->i32 {return self->x;}
    pub func second($self)->i32 {return 2;}
}
func<T:Both> read(v:T)->i32 { return v.first()+v.second(); }
func main()->i32 {return read(Value{40});}
"#;

#[test]
fn structural_requirements_do_not_expand_bindings() {
    let (_, out) = compile(&format!("{GROUP}{USE}"));
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn every_public_method_is_required() {
    let source = USE
        .replace("func second", "func other")
        .replace("+v.second()", "");
    let (_, out) = compile(&format!("{GROUP}{source}"));
    assert!(
        !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("second"),
        "{out:?}"
    );
}

#[test]
fn imported_groups_respect_visibility() {
    let source = format!(
        "import provider;\n{}",
        USE.replace("T:Ops", "T:provider::Ops")
    );
    let (_, out) = compile_files(
        &source,
        &[("provider.mml", &format!("export {}", GROUP.trim()))],
    );
    assert!(out.status.success(), "{out:?}");
    let (_, out) = compile_files(&source, &[("provider.mml", GROUP)]);
    assert!(
        !out.status.success()
            && String::from_utf8_lossy(&out.stderr).contains("inaccessible macro unit"),
        "{out:?}"
    );
}

#[test]
fn imported_signature_resolves_types_in_defining_module() {
    let provider = "export unit Data { pub x:i32; } export macro unit Ops { pub func get($self)->Data = missing!(); }";
    let source = r#"
import provider;
unit Data {}
generic Get(T) = T:provider::Ops;
unit Value {}
impl Value { pub func get($self)->provider::Data {return provider::Data{42};} }
func<T:Get> read(v:T)->i32 {return v.get().x;}
func main()->i32 {return read(Value{});}
"#;
    let (_, out) = compile_files(source, &[("provider.mml", provider)]);
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn empty_public_set_is_rejected() {
    let (_, out) = compile(&format!("{}{USE}", GROUP.replace("pub func", "func")));
    assert!(
        !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("no public methods"),
        "{out:?}"
    );
}

#[test]
fn derived_and_independently_bound_methods_satisfy_the_same_group() {
    let (_, out) = compile(include_str!(
        "../../crates/examples/sources/type_bound_macros.mml"
    ));
    assert!(out.status.success(), "{out:?}");
}
