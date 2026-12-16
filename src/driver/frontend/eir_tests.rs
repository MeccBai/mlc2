use super::*;
use mlc_builder::{llvm::IrCompiler, paths::HOST_TRIPLET, project::SafeConfig};

fn generate_eir(source: &str, safe: SafeConfig, optimized: bool) -> Result<String, Report> {
    let root = tempfile::tempdir().unwrap();
    let entry = root.path().join("main.mml");
    std::fs::write(&entry, source).unwrap();
    let plan = super::test_support::plan(&entry);
    let generated = generate_with_module_configs(
        &plan,
        HOST_TRIPLET,
        TargetKind::Bin,
        mlc_codegen::CodegenConfig {
            debug_info: false,
            optimized,
        },
        optimized,
        &HashMap::new(),
        None,
        std::time::Duration::from_secs(3),
        safe,
        false,
        None,
        None,
    )?;
    Ok(generated.modules.into_iter().map(|(_, ir)| ir).collect())
}

#[test]
fn integer_overflow_checks_are_independent_of_optimization() {
    let source = "func add(a:i32,b:i32)->i32{return a+b;} func main()->i32{return add(1,2);}";
    for optimized in [false, true] {
        let checked = generate_eir(source, SafeConfig::default(), optimized).unwrap();
        assert!(!checked.contains("with.overflow"));
        let safe = toml::from_str("Divide = false").unwrap();
        let unchecked = generate_eir(source, safe, optimized).unwrap();
        assert!(unchecked.contains(" = add i32"));
        assert!(!unchecked.contains("with.overflow"));
    }
}

#[test]
fn float_division_is_unguarded() {
    let source = "func divide(x:f64,y:f64)->f64{return x/y;} func main()->i32{return 0;}";
    let ir = generate_eir(source, SafeConfig::default(), false).unwrap();
    assert!(ir.contains("fdiv double") && !ir.contains("llvm.trap"));
}

#[test]
fn division_and_remainder_respect_divide_guards() {
    let source = "func divide(x:f64,y:f64)->f64{return x/y;} \
        func test(x:i32,y:i32)->bool{return y!=0 && x%y!=0;} \
        func discarded(x:i32,y:i32){val unused = x/y;} \
        func main()->i32{return 0;}";
    let safe = SafeConfig::default();
    let ir = generate_eir(source, safe, true).unwrap();
    assert!(ir.contains("fdiv double"), "{ir}");
    assert!(ir.contains("srem i32"), "{ir}");
    assert!(ir.contains("llvm.trap"), "{ir}");
    let root = tempfile::tempdir().unwrap();
    IrCompiler::init(HOST_TRIPLET)
        .unwrap()
        .emit(ir, &root.path().join("main.obj"))
        .unwrap();

    let project: mlc_builder::project::ProjectFile = toml::from_str(
        "[Safe]\nDivide = false\n[Project]\nName = \"checks\"\nVersion = \"1.0.0\"\nOutputDir = \"build\"\nTargets = []",
    ).unwrap();
    let disabled = project.safe.for_mode(Default::default());
    assert_eq!(
        disabled,
        SafeConfig {
            divide: false,
            ..safe
        }
    );
    let ir = generate_eir(source, disabled, true).unwrap();
    assert!(!ir.contains("llvm.trap"), "{ir}");
}

#[test]
fn static_zero_divisors_are_rejected_independently_of_runtime_guards() {
    let safe = SafeConfig {
        divide: false,
        ..SafeConfig::default()
    };
    for (body, divisor) in [
        ("return x/0;", "0"),
        ("const zero=0;return x/zero;", "zero"),
        ("return x / (2 - 2);", "(2 - 2)"),
        ("var value=x;value /= 0;return value;", "0"),
        ("return x%0;", "0"),
    ] {
        let source = format!("func divide(x:i32)->i32{{{body}}} func main()->i32{{return 0;}}");
        let report = generate_eir(&source, safe, false).unwrap_err();
        let issue = &report.diagnostics[0];
        assert_eq!(issue.message, "[Safe] division by zero", "{source}");
        assert_eq!(
            &source[issue.source.as_ref().unwrap().span.clone()],
            divisor
        );
    }

    for (expr, reason) in [
        ("i32::min()/(-1)", "MIN / -1"),
        ("(-2147483647-1)%(-1)", "MIN % -1"),
        ("2147483647+1", "integer overflow"),
    ] {
        let source = format!("func main()->i32{{return {expr};}}");
        let report = generate_eir(&source, safe, false).unwrap_err();
        let message = &report.diagnostics[0].message;
        assert!(message.starts_with("[Safe]") && message.contains(reason), "{message}");
    }

    // The zero in the following multiplication is not the divisor.
    generate_eir(
        "func divide(x:i32)->i32{return x/2*0;} func main()->i32{return 0;}",
        safe,
        false,
    )
    .unwrap();
}

#[test]
fn lifetime_check_uses_signature_and_can_be_disabled() {
    let source = "func bad()->$i32{var x=1;return @x;} func main()->i32{return 0;}";
    let error = generate_eir(source, SafeConfig::default(), false)
        .unwrap_err()
        .to_string();
    assert!(error.contains("Returning a reference"), "{error}");
    let safe = SafeConfig {
        lifetime_check: false,
        ..SafeConfig::default()
    };
    generate_eir(source, safe, false).unwrap();
    generate_eir(
        "func pass(x:$i32)->$i32{return x;} func main()->i32{return 0;}",
        SafeConfig::default(),
        false,
    )
    .unwrap();
}

#[test]
fn constant_generics_specialize_functions_and_array_types() {
    let ir = generate_eir(
        r#"
unit<T,const N:u64> Buffer {pub data:[T:N];};
func<T,const N:u64> buffer(value:T)->Buffer<T,N> {
    var data:[T:N]=[value];
    return Buffer<T,N>{data};
}
func<const B:bool> flag()->bool {return B;}
func<const S:str> label()->str {return S;}
func<const F:f64> float()->f64 {return F;}
func<const A:[i32:2]> first_item()->i32 {return A[0];}
enum Color { Red, Blue };
func<const C:Color> color()->Color {return C;}
func main()->i32 {
    const n:u64=3;
    var first=buffer<i32,2>(9);
    var second=buffer<i32,n>(8);
    var decision=flag<true>();
    var other=flag<false>();
    var text=label<"text">();
    var number=float<-1.5>();
    var calculated=float<(1.25 + 2.0)>();
    var selected=color<Color::Blue>();
    const items:[i32:2]=[4,5];
    var item=first_item<items>();
    return first.data[0]+second.data[0];
}
"#,
        SafeConfig::default(),
        false,
    )
    .unwrap();
    assert!(ir.contains("[2 x i32]"), "{ir}");
    assert!(ir.contains("[3 x i32]"), "{ir}");
    let calls: std::collections::HashSet<_> = ir
        .lines()
        .filter(|line| line.contains("call ") && line.contains("main::flag"))
        .map(|line| line.split_once("@").unwrap().1)
        .collect();
    assert_eq!(calls.len(), 2, "{ir}");
}

#[test]
fn rejects_a_runtime_generic_argument() {
    let report = generate_eir(
        "func<const B:bool> flag()->bool{return B;} func main(){var runtime=true;flag<runtime>();}",
        SafeConfig::default(),
        false,
    )
    .unwrap_err();
    assert!(
        report.to_string().contains("known at compile time"),
        "{report}"
    );
}

#[test]
fn array_bounds_check_constant_indices_without_a_runtime_guard() {
    let safe: SafeConfig = toml::from_str("ArrayBounds = false").unwrap();
    for (source, index) in [
        ("func main()->i32{var a=[1,2];return a[2];}", "2"),
        ("func main()->i32{var a=[1,2];return a[-1];}", "-1"),
        ("func main()->i32{var a=[1,2];return a[1+1];}", "1+1"),
        (
            "func main()->i32{const a:[i32:2]=[1,2];const x=a[2];return x;}",
            "2",
        ),
        (
            "global val a=[1,2];global val x=a[3];func main()->i32{return x;}",
            "3",
        ),
    ] {
        let report = generate_eir(source, safe, false).unwrap_err();
        let diagnostic = &report.diagnostics[0];
        assert!(
            diagnostic.message.contains("out of bounds for length 2"),
            "{report}"
        );
        assert_eq!(
            &source[diagnostic.source.as_ref().unwrap().span.clone()],
            index
        );
    }
}

#[test]
fn dynamic_array_indices_are_guarded_only_when_enabled() {
    let source = "func at(index:i32)->i32{var a=[1,2];return a[index];}         func pointer_at(p:$i32,index:i32)->i32{return p[index];}         func main()->i32{var a=[1,2];return a[1];}";
    let safe = SafeConfig::default();
    let guarded = generate_eir(source, safe, true).unwrap();
    assert_eq!(
        guarded.matches(r#"call void @"llvm.trap"()"#).count(),
        1,
        "{guarded}"
    );
    assert!(
        guarded.contains("sext i32") && guarded.contains("icmp ult i64"),
        "{guarded}"
    );
    let root = tempfile::tempdir().unwrap();
    IrCompiler::init(HOST_TRIPLET)
        .unwrap()
        .emit(guarded, &root.path().join("main.obj"))
        .unwrap();
    let unchecked = generate_eir(
        source,
        SafeConfig {
            array_bounds: false,
            ..safe
        },
        true,
    )
    .unwrap();
    assert!(!unchecked.contains("llvm.trap"), "{unchecked}");
}
