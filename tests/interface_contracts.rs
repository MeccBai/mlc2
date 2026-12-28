mod support;

use std::{fs, process::Command};

fn check(source: &str, error: Option<&str>) {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("main.mml"), source).unwrap();
    fs::write(root.path().join("config.toml"), "").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root.path())
        .env("MLC", support::library())
        .args(["ll", "main.mml", "--config", "config.toml"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert_eq!(
        result.status.success(),
        error.is_none(),
        "{source}\n{stderr}"
    );
    if let Some(message) = error {
        assert!(stderr.contains(message), "{source}\n{stderr}");
    }
}

#[test]
fn string_return_obeys_the_interface_signature() {
    let source = r#"
generic Named(T) = interface T { func name($self) -> str; };
unit Item {}
impl Item {
    pub func name($self) -> str { return "item"; }
}
func<T:Named> read(item:$T) -> str { return item->name(); }
func main() -> i32 { val item=Item{}; val s = read(@item); return cast<i32>(str::len(s))-4; }
"#;
    check(source, None);
    let marked = source.replace("name($self) -> str", "name('$self) -> 'str");
    check(&marked, None);
    let by_value = source
        .replace("item:$T", "item:T")
        .replace("item->name()", "item.name()")
        .replace("read(@item)", "read(item)");
    check(&by_value, Some("Returning a reference"));
    check(&by_value.replace("name($self)", "name('$self)"), None);
    check(
        "func bad()->str {var data:[i8:1]=[65];return str::from_parts(@data[0],1);}func main(){}",
        Some("Returning a reference"),
    );
    check(
        &source.replace("-> str;", "-> mut str;"),
        Some("required interface"),
    );
}

#[test]
fn reference_method_hint_requires_an_actual_method() {
    for (ty, method) in [
        ("Vec", "len"),
        ("Rc", "strong_count"),
        ("Arc", "strong_count"),
    ] {
        let source = format!(
            "import std; func peek(v:$std::{ty}<i32>)->u64{{return v->{method}();}} func main()->i32{{return 0;}}"
        );
        check(&source, None);
        check(&source.replace("v->", "v."), Some(&format!("->{method}(")));
    }
    check(
        "unit A {} func peek(v:$A){v.unknown();}func main(){}",
        Some("Unknown interface"),
    );
}
