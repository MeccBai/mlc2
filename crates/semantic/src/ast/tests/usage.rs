use super::build;
use crate::diagnostic::warning::Warning;

#[test]
fn expression_branch_keeps_the_enclosing_return_type_and_warns_once() {
    let source = r#"
union Input = i32 ? str;
union Output = bool ? str;
func convert(x:Input, ready:bool)->Output {
    val ok = if ready {
        val unused = 1;
        val n = x?;
        n == 42
    } else { false };
    return Output{ok};
}"#;
    let ast = super::valid(source);
    let warnings = &ast.config.warning_handle().warnings;
    assert_eq!(warnings.len(), 1);
    let info = warnings.iter().next().unwrap();
    assert!(matches!(&info.warning, Warning::UnusedVariable { name } if name == "unused"));
    assert_eq!(&source[info.span.start..info.span.end], "unused");
}

#[test]
fn unused_union_binding_is_reported_once_across_arms() {
    let ast = super::valid(
        "union U = i32 | bool; func main(){val x=U{1}; match (p=@x) { i32=>{}, bool=>{} }}",
    );
    let warnings = &ast.config.warning_handle().warnings;
    assert_eq!(warnings.len(), 1);
    assert!(
        warnings
            .iter()
            .any(|info| matches!(&info.warning, Warning::UnusedVariable { name } if name == "p"))
    );
}

#[test]
fn unused_local_points_to_its_name() {
    let source = "func main() -> i32 { var unused = 10; return 0; }";
    let ast = build(source);
    assert!(!ast.config.is_poisoned());
    let info = ast
        .config
        .warning_handle()
        .warnings
        .iter()
        .find(|info| matches!(&info.warning, Warning::UnusedVariable { name } if name == "unused"))
        .expect("unused local warning");
    assert_eq!(&source[info.span.start..info.span.end], "unused");
}

#[test]
fn constant_folding_preserves_source_usage() {
    let ast = build("func main() -> i32 { const a = 10; val b = a; return b; }");
    assert!(!ast.config.is_poisoned());
    assert!(ast.config.warning_handle().warnings.is_empty());
}

#[test]
fn only_unnecessary_source_var_is_reported() {
    let source = r#"
unit Cell { pub x:i32; }
impl Cell {
    pub func bump($mut self) { self->x += 1; }
}
func main()->i32 {
    var plain = 1;
    var nested = 2;
    var direct = 3;
    var field = Cell{4};
    var method = Cell{5};
    var data = [1,2];
    var borrowed = 7;
    var unused = 8;
    val fixed = 9;
    if plain > 0 { nested += 1; }
    direct = 0;
    field.x = 2;
    data[0] = 4;
    method.bump();
    val ptr = @mut borrowed;
    return plain + nested + direct + field.x + method.x + data[0] + $ptr + fixed;
}"#;
    let ast = super::valid(source);
    let warnings = &ast.config.warning_handle().warnings;
    let candidates: Vec<_> = warnings
        .iter()
        .filter_map(|w| match &w.warning {
            Warning::UnnecessaryVar { name } => Some(name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(candidates, ["plain"]);
    assert!(
        warnings
            .iter()
            .any(|w| matches!(&w.warning, Warning::UnnecessaryMutBorrow { name } if name == "ptr"))
    );
    assert_eq!(warnings.len(), 3);
}

#[test]
fn val_suggestion_in_expression_scope_and_through_reference() {
    let ast = super::valid(
        "func main()->i32 { var n=0; var ptr=@mut n; $ptr=1; return if n>0 { var x=n; x } else { 0 }; }",
    );
    let mut names: Vec<_> = ast
        .config
        .warning_handle()
        .warnings
        .iter()
        .filter_map(|w| match &w.warning {
            Warning::UnnecessaryVar { name } => Some(name.as_str()),
            _ => None,
        })
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["ptr", "x"]);
}

#[test]
fn exclusive_borrow_suggestions_are_local_and_staged() {
    let ast = super::valid(
        r#"
unit Cell { pub x:i32; }
impl Cell {
    pub func read($mut self)->i32 { return self->x; }
    pub func write($mut self) { self->x += 1; }
}
func inspect(input:$mut i32)->i32 { return $input; }
func write(out:$mut i32) { $out=2; }
func forward(p:$mut i32)->i32 { return inspect(p); }
func main()->i32 { var n=1; val ptr=@mut n; return $ptr; }
"#,
    );
    let warnings = &ast.config.warning_handle().warnings;
    let mut names = Vec::new();
    for w in warnings {
        match &w.warning {
            Warning::PossiblyUnnecessaryMutParameter { name }
            | Warning::UnnecessaryMutBorrow { name } => names.push(name.as_str()),
            other => panic!("unexpected warning {other:?}"),
        }
    }
    names.sort_unstable();
    assert_eq!(names, ["input", "ptr", "self"]);
}

#[test]
fn no_warning_is_local_to_the_callable_and_preserves_errors() {
    let ast = super::valid(
        r#"
unit Cell { pub x:i32; }
impl Cell {
    #[no_warning]# pub func read($mut self)->i32 { return self->x; }
}
#[no_warning]# func destroy(lock:$mut u64) {}
#[no_warning]# export const func constant()->i32 { var hidden=1; return hidden; }
func<T> inner(x:T)->T { var visible=x; return visible; }
#[no_warning]# func outer()->i32 { var a=1; return inner(a); }
#[no_warning]# func<T> quiet(x:T)->T { var hidden=x; return hidden; }
func main()->i32 { var after=outer();return quiet(after); }
"#,
    );
    let mut names: Vec<_> = ast
        .config
        .warning_handle()
        .warnings
        .iter()
        .map(|w| match &w.warning {
            Warning::UnnecessaryVar { name } => name.as_str(),
            other => panic!("unexpected warning {other:?}"),
        })
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["after", "visible"]);
    super::invalid_semantics("#[no_warning]# func main(){ val a=1; a=2; }");
}

#[test]
fn nested_scope_usage_is_counted_before_warning() {
    let ast =
        build("func main() -> i32 { var a = 10; if (a == 10) { var unused = a; } return a; }");
    assert!(!ast.config.is_poisoned());
    let unused: Vec<_> = ast
        .config
        .warning_handle()
        .warnings
        .iter()
        .filter_map(|info| match &info.warning {
            Warning::UnusedVariable { name } => Some(name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(unused, ["unused"]);
}

#[test]
fn parameter_binding_and_referent_have_independent_mutability() {
    super::invalid_syntax("func f(val n:i32) {}");
    for source in [
        "func f(n:i32) { n = 1; }",
        "func f(n:i32) { n += 1; }",
        "func f(p:$mut i32, q:$mut i32) { p = q; }",
        "func f(var p:$i32) { $p = 1; }",
        "func f(n:i32) { val p = @mut n; }",
        "func<T> f(n:T) { n = n; } func main(){ f(1); }",
    ] {
        super::invalid_semantics(source);
    }
    super::valid("func f(var n:i32, p:$mut i32) { n += 1; $p = n; }");
    super::valid("func f(var p:$mut i32, q:$mut i32) { p = q; $p = 1; }");
    super::valid("func<T> f(var n:T, m:T)->T { n = m; return n; } func main(){ val x = f(1,2); }");
    super::valid("export const func f(var x:i32)->i32 { x += 1; return x; }");
    super::valid("func f(env var n:i32) { n += 1; }");
}

#[test]
fn parameter_var_warning_only_for_redundant_binding_mutability() {
    let ast = super::valid("func f(var x:i32, var y:i32, var p:$mut i32) { x += y; $p = x; }");
    let mut names: Vec<_> = ast
        .config
        .warning_handle()
        .warnings
        .iter()
        .filter_map(|w| match &w.warning {
            Warning::UnnecessaryVarParameter { name } => Some(name.as_str()),
            _ => None,
        })
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["p", "y"]);
}

#[test]
fn ignored_returns_warn_only_at_discarded_calls() {
    let source = r#"
unit Cell { pub x:i32; }
impl Cell { pub func read($self)->i32 { return self->x; } }
func answer()->i32 { return 42; }
func consume(x:i32) -> i32 { return x; }
func<T> run() { consume(answer()); }
#[no_warning]# func quiet() { answer(); }
func main()->i32 {
    val cell = Cell{1};
    cell.read();
    answer();
    run<i32>();
    quiet();
    val n = answer();
    return consume(n);
}
"#;
    let ast = super::valid(source);
    let mut sites = ast
        .config
        .warning_handle()
        .warnings
        .iter()
        .filter_map(|info| {
            if let Warning::IgnoredReturnValue { ty } = &info.warning {
                assert_eq!(ty, "i32");
                Some(&source[info.span.start..info.span.end])
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    sites.sort_unstable();
    assert_eq!(sites, ["answer()", "cell.read()", "consume(answer())"]);
}
