use super::*;
mod layout;
mod separation;

#[test]
fn capability_alias_formats_nested_types_and_renames_uses() {
    let source = "generic reader(t)=interface t{using result_type=Tuple<t::Item,Vec<t>>;func get($self)->result_type;}&&Copy(result_type);";
    let output = stable(source);
    assert!(
        output.contains("using result_type = Tuple<t::Item, Vec<t>>;"),
        "{output}"
    );
    let mut plan = RenamePlan::default();
    plan.collect(source).unwrap();
    plan.validate().unwrap();
    let renamed = plan.rewrite(source).unwrap();
    for term in ["using ResultType", "-> ResultType", "Copy(ResultType)"] {
        assert!(renamed.contains(term), "{renamed}");
    }
    stable(&renamed);
}

#[test]
fn capability_interfaces_keep_generic_delimiters_and_scoped_names() {
    let source = "generic source_type(t)=interface<output:Numeric> t{using field_type;func GetValue($self,env Scale:i32)->output;}&&all(std::meta::members_of<t>(),Display<i32>);";
    let output = stable(source);
    for term in [
        "source_type(t)",
        "interface<output: Numeric>",
        "members_of<t>()",
        "Display<i32>",
    ] {
        assert!(output.contains(term), "{output}");
    }
    let mut plan = RenamePlan::default();
    plan.collect(source).unwrap();
    plan.validate().unwrap();
    let renamed = plan.rewrite(source).unwrap();
    for term in [
        "SourceType(T)",
        "Output: Numeric",
        "using FieldType",
        "get_value",
        "env scale",
        "-> Output",
    ] {
        assert!(renamed.contains(term), "{renamed}");
    }
    stable(&renamed);
}

#[test]
fn question_mark_separates_variants_but_attaches_to_operands() {
    let text = stable("union A=i32?str;enum S=Ok?Err;func f(a:A)->A{return A{a ? + 1};}");
    for part in ["i32 ? str", "Ok ? Err", "a? + 1"] {
        assert!(text.contains(part), "{text}");
    }
}

#[test]
fn preserves_lifetime_markers() {
    let text = stable("impl Point { func get('$self,a:$'$i32)->'$i32; }");
    for part in ["'$self", "$'$i32", "-> '$i32"] {
        assert!(text.contains(part), "{text}");
    }
}

#[test]
fn preserves_integer_prefix_case_and_separators() {
    let text = stable("func main(){var x=[0Xff_FF,0b10_01,0O7_55,1_000,012];}");
    for literal in ["0Xff_FF", "0b10_01", "0O7_55", "1_000", "012"] {
        assert!(text.contains(literal), "{text}");
    }
}

#[test]
fn formats_resource_declaration_and_handle_type() {
    let text = stable(
        "resource<T> Handle:$T{null=null;no_send=true;deconstruct=release<T>(self);} func run(p:res<Handle,$i32>){}",
    );
    assert!(text.contains("no_send = true;"), "{text}");
    assert!(text.contains("release<T>(self)"), "{text}");
    assert!(text.contains("res<Handle, $i32>"), "{text}");
}

fn stable(source: &str) -> String {
    let output = format(source).unwrap_or_else(|error| panic!("{error}\n{source}"));
    assert_eq!(
        format(&output).unwrap(),
        output,
        "formatting must be idempotent"
    );
    let lexed = lexer::tokenize(&output).unwrap();
    let original = lexer::tokenize(source).unwrap();
    let (module, _) = parser::parse(&original.tokens, source.len());
    let sorted = imports::sorted(source, &module.unwrap());
    let original = lexer::tokenize(sorted.as_deref().unwrap_or(source)).unwrap();
    let comment_gaps = |lexed: &lexer::Lexed| {
        lexed
            .comments
            .iter()
            .map(|comment| {
                lexed
                    .tokens
                    .partition_point(|(_, span)| span.end <= comment.span.start)
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        comment_gaps(&original),
        comment_gaps(&lexed),
        "comments must stay between the same tokens"
    );
    let (module, errors) = parser::parse(&lexed.tokens, output.len());
    assert!(module.is_some() && errors.is_empty(), "{errors:?}");
    output
}

#[test]
fn fixed_indentation_and_spacing() {
    assert_eq!(
        stable("func main(){var a:i32=1;return;}"),
        "func main() {\n    var a: i32 = 1;\n    return;\n}\n"
    );
}

#[test]
fn documentation_stays_with_the_following_declaration() {
    let output = stable(
        "func a(){}doc{summary:\"Identity\",param @1:\"input\",returns:\"output\"}func f(x:i32)->i32{return x;}",
    );
    assert!(output.contains("}\n\n\ndoc {\n    summary: \"Identity\",\n    param @1: \"input\",\n    returns: \"output\"\n}\nfunc f"), "{output}");
}

#[test]
fn formats_type_bound_macros_and_macro_units() {
    let output = stable(
        "macro<T> func dump!($self){}macro unit DumpAble{pub func dump($self)=dump!();}unit Point:DumpAble&&Other{}",
    );
    assert!(output.contains("macro<T> func dump!($self)"), "{output}");
    assert!(
        output.contains("pub func dump($self) = dump!();"),
        "{output}"
    );
    assert!(output.contains("DumpAble && Other"), "{output}");
}

#[test]
fn comments_keep_their_token_gaps() {
    let source = "// 文件头\r\nfunc main(){\r\n// entry\r\nvar a=1;\r\n// before\r\na = a + 1;\r\n// empty tail\r\n}\r\n// EOF";
    let output = stable(source);
    assert!(output.contains("    var a = 1;\n    // before\n"));
    assert!(output.contains("a = a + 1"));
    assert!(output.ends_with("// EOF\n"));
    assert_eq!(lexer::tokenize(source).unwrap().comments.len(), 5);
}

#[test]
fn empty_files_blocks_and_adjacent_comments() {
    assert_eq!(stable(""), "");
    assert_eq!(stable("// alone"), "// alone\n");
    stable("// one\n// two\nfunc main(){\n// empty\n}");
    stable("func main(){var x=1;\n// a\n// b\nx=x+1;}");
    stable("// keep trailing spaces   \n// block");
    stable("func main(){var x=1 .value;}");
}

#[test]
fn refuses_invalid_syntax_but_does_not_resolve_names() {
    assert!(matches!(
        format("func main(){var a;}"),
        Err(FormatError::Syntax(_))
    ));
    assert!(matches!(format("`"), Err(FormatError::Lexical(_))));
    stable("import unavailable::module; func main(){var x:Unknown = missing();}");
}

#[test]
fn preserves_macro_generic_and_expression_tokens() {
    stable(
        "func<T> identity(x:T)->T{return x;} func main(){var x=identity<i32>(1);print!(\"{}\",x);if(x<2){x=-x;}else if(x>4){x=x-1;}}",
    );
    stable("unit P{pub value:i32;}func main(){var p=P{1};var a:[i32:2]=[1,2];a[0]=p.value;}");
}

#[test]
fn repository_sources_are_idempotent() {
    fn visit(path: &std::path::Path) {
        for entry in std::fs::read_dir(path).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                visit(&path);
            } else if path
                .extension()
                .is_some_and(|extension| extension == mlc_manifest::SOURCE_EXTENSION)
            {
                stable(&std::fs::read_to_string(path).unwrap());
            }
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    visit(&root.join("packages"));
    visit(&root.join("crates/examples/sources"));
}

#[test]
fn const_function_declarations_share_the_formatting_pipeline() {
    let output = stable(
        "export const func<T> identity(x:T)->T{return x;}func main(){const a=identity<i32>(1);}",
    );
    assert!(output.starts_with("export const func<T> identity"));
}

#[test]
fn preserves_a_leading_utf8_bom_when_sorting_imports() {
    let source = "\u{feff}import long::name;import a;func main(){}";
    let output = stable(source);
    assert_eq!(
        output,
        format!("\u{feff}{}", stable(lexer::without_utf8_bom(source)))
    );
}

#[test]
fn write_suffixes_are_tight_without_changing_multiplication() {
    let stored = stable("impl A { func next($mut 'self)->'$i32; func read($'self)->'$i32; }");
    assert!(
        stored.contains("$mut 'self") && stored.contains("$'self"),
        "{stored}"
    );
    let out = stable("impl A { func put($mut self * 1,v:$i32 ' 1){var x=1*2;} }");
    for term in ["$mut self*1", "$i32'1", "1 * 2"] {
        assert!(out.contains(term), "{out}");
    }
}

#[test]
fn macro_unit_capability_keeps_qualified_paths() {
    let output = stable("generic Both(T)=T:provider::Ops&&T:Other;");
    assert!(output.contains("provider::Ops &&"), "{output}");
}

#[test]
fn api_status_fields_stay_with_the_declaration() {
    let output = stable(
        r#"doc{since:"1",deprecated:"old",replacement:"Use 'read()' or ‘read_async()’.",unstable:"preview",safety:"valid pointer"}func f(){}"#,
    );
    assert!(output.contains("Use 'read()' or ‘read_async()’."));
    for key in ["since", "deprecated", "replacement", "unstable", "safety"] {
        assert!(output.contains(&format!("\n    {key}: \"")), "{output}");
    }
}
