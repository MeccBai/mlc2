use super::{TempGlobalStmt, parse_filtered, parse_filtered_parallel};
use crate::lexer::tokenize;
use rayon::ThreadPoolBuilder;

// Each group crosses several possible split points, including braces that
// don't end a declaration. Reusing the fixture keeps failures reproducible.
const GROUP: &str = r#"
// A comment with unbalanced braces }}}
doc { summary: "容器 {", generics @1: "type", member @1: "value" }
unit BoxNUM<T> { pub value:T; }
global val initialNUM = BoxNUM<i32>{1};
export using _ = {std::Option, std::collection::HashMap,};
doc { param @1: "input", returns: "result" }
export const func checkedNUM(n:i32)->i32 check n>0 override {} {return n;}
#[os(windows)]# func disabledNUM() {
    val callback = (x:i32)->i32 {return (x+1);};
}
func nestedNUM() {
    val callback = (x:i32)->i32 {return (x+2);};
    anonymous { if (true) { consume("}"); } }
}
macro func printNUM!(pattern:str,args:std::meta::Args<std::fmt::Display>){
    static for arg in args { consume(arg); }
}
"#;

fn include(attrs: &[String]) -> Result<bool, String> {
    Ok(attrs.is_empty())
}

#[test]
fn ordered_declarations_docs_and_lifted_functions_match_serial() {
    const GROUPS: usize = 144;
    let source: String = (0..GROUPS)
        .map(|i| GROUP.replace("NUM", &i.to_string()))
        .collect();
    let lexed = tokenize(&source).unwrap();
    assert!(lexed.tokens.len() > 20_000);
    let (module, docs, errors) = parse_filtered(&lexed.tokens, source.len(), include);
    assert!(errors.is_empty(), "{errors:?}");
    let module = module.unwrap();
    let documented = module.iter().filter(|(_, span)| docs.id(*span).is_some());
    assert_eq!(documented.count(), GROUPS * 2);
    let lifted = module.iter().filter(|(item, _)| {
        matches!(item, TempGlobalStmt::Func(f) if f.symbol.name.starts_with("$lambda$"))
    });
    assert_eq!(lifted.count(), GROUPS);
    let bindings = serde_json::to_vec(&docs).unwrap();
    for jobs in [1, 2, 4] {
        let pool = ThreadPoolBuilder::new().num_threads(jobs).build().unwrap();
        let (actual, pool_docs, errors) =
            pool.install(|| parse_filtered_parallel(&lexed, source.len(), include));
        assert!(errors.is_empty(), "{jobs} workers: {errors:?}");
        assert!(actual.as_ref() == Some(&module), "{jobs} workers");
        assert_eq!(serde_json::to_vec(&pool_docs).unwrap(), bindings);
    }
}

#[test]
fn chunk_failures_preserve_serial_diagnostic_order_and_absolute_spans() {
    let pool = ThreadPoolBuilder::new().num_threads(4).build().unwrap();
    let variants = (0..256)
        .map(|i| format!("V{i}"))
        .collect::<Vec<_>>()
        .join(",");
    let padding: String = (0..40)
        .map(|i| format!("enum E{i} {{ {variants} }};\n"))
        .collect();
    for broken in [
        "func broken() { var x = ; }",
        "func broken() {",
        r#"doc { param @2: "missing" } func first(x:i32) {}
           doc { returns: "void" } func second() {}"#,
    ] {
        let source = format!("{padding}{broken}");
        let lexed = tokenize(&source).unwrap();
        let (module, docs, errors) = parse_filtered(&lexed.tokens, source.len(), include);
        assert!(!errors.is_empty(), "invalid test fixture: {broken}");
        let (actual, pool_docs, diagnostics) =
            pool.install(|| parse_filtered_parallel(&lexed, source.len(), include));
        assert!(module == actual, "{broken}");
        assert_eq!(
            serde_json::to_vec(&docs).unwrap(),
            serde_json::to_vec(&pool_docs).unwrap()
        );
        // Chumsky Rich::eq only compares spans. Include reasons and contexts too.
        assert_eq!(
            format!("{diagnostics:?}"),
            format!("{errors:?}"),
            "{broken}"
        );
    }
}
