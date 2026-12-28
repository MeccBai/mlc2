use super::stable;

#[test]
fn macro_bindings_group_like_single_line_declarations() {
    let first = "pub func dump($self) = dump!<Point>();";
    let second = "pub func show($self) = show!<Point>();";
    let single = stable(&format!("impl Point {{{first}func read(){{}}}}"));
    assert!(single.contains(";\n\n    func read"), "{single}");
    let group = stable(&format!(
        "global val x=1;impl Point {{{first}\n\n\n{second}func read(){{}}}}"
    ));
    assert!(group.contains("1;\n\nimpl Point"), "{group}");
    assert!(group.contains(";\n    pub func show"), "{group}");
    assert!(group.contains(";\n\n\n    func read"), "{group}");
}

#[test]
fn declarations_have_exact_blank_line_counts_without_eof_padding() {
    let output = stable("unit A{};union B = i32 | bool;generic C{};func f(){}func g(){}");
    assert!(output.contains("};\n\nunion B"), "{output}");
    assert!(output.contains("bool;\n\ngeneric C"), "{output}");
    assert!(output.contains("};\n\nfunc f"), "{output}");
    assert!(output.contains("}\n\n\nfunc g"), "{output}");
    assert!(output.ends_with("}\n"));
    assert!(!output.ends_with("}\n\n"));
}

#[test]
fn inferred_using_group_keeps_the_import_gap() {
    let output = stable("import std;using _={std::Vec,std::Option};func f(){}");
    assert!(output.starts_with("import std;\n\nusing _ = "), "{output}");
}

#[test]
fn imports_and_using_have_separate_group_gaps() {
    let output = stable("export import a;import b;export using C=D;func f(){}");
    assert!(
        output.starts_with("export import a;\nimport b;\n\n\nexport using C = D;\n\nfunc f"),
        "{output}"
    );
}

#[test]
fn leading_comments_follow_the_declaration_gap() {
    let output = stable("func a(){}\n// implementation note\n#[test]# func b(){}");
    assert!(
        output.contains("}\n\n\n// implementation note\n#[test]#\nfunc b"),
        "{output}"
    );
}

#[test]
fn import_and_using_groups_count_declarations() {
    for (source, expected) in [
        ("import a;func f(){}", "import a;\n\nfunc f"),
        (
            "import a;import b;func f(){}",
            "import a;\nimport b;\n\n\nfunc f",
        ),
        ("using A=B;func f(){}", "using A = B;\n\nfunc f"),
        (
            "using A=B;using C=D;func f(){}",
            "using A = B;\nusing C = D;\n\n\nfunc f",
        ),
        (
            "import a;using A=B;using C=D;func f(){}",
            "import a;\n\nusing A = B;\nusing C = D;\n\n\nfunc f",
        ),
    ] {
        assert!(stable(source).starts_with(expected), "{source}");
    }
    assert_eq!(stable("import a;"), "import a;\n");
    assert_eq!(stable("using A=B;"), "using A = B;\n");
}

#[test]
fn imports_sort_by_depth_then_length_with_stable_ties() {
    let output = stable(
        "import a::b::c;import longer;export import z;import zz::b;import x::y;import a::b;func f(){}",
    );
    assert!(output.starts_with("export import z;\nimport longer;\nimport x::y;\nimport a::b;\nimport zz::b;\nimport a::b::c;\n\n\nfunc f"), "{output}");
    assert!(
        stable("import zz;using A=B;import a;")
            .starts_with("import zz;\n\nusing A = B;\n\nimport a;")
    );
}

#[test]
fn import_comments_move_with_their_declarations() {
    let output =
        stable("// header\r\nimport longer;\r\n// short\r\nexport import a;\r\nfunc f(){}");
    assert!(
        output.starts_with("// header\n// short\nexport import a;\nimport longer;\n\n\nfunc f"),
        "{output}"
    );
}

#[test]
fn global_declaration_groups_get_the_same_gap_as_imports() {
    let output = stable("import a;using A=B;global val a=1;global val b=2;func main(){}");
    assert!(
        output.starts_with(
            "import a;\n\nusing A = B;\n\nglobal val a = 1;\nglobal val b = 2;\n\n\nfunc main"
        ),
        "{output}"
    );
    let output = stable("global val a=1;func main(){}");
    assert!(
        output.starts_with("global val a = 1;\n\nfunc main"),
        "{output}"
    );
}
