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
    )?;
    Ok(generated.modules.into_iter().map(|(_, ir)| ir).collect())
}

#[test]
fn division_guards_cover_float_and_integer_and_survive_optimization() {
    let source = "func divide(x:f64,y:f64)->f64{return x/y;} \
        func test(x:i32,y:i32)->bool{return y!=0 && x%y!=0;} \
        func discarded(x:i32,y:i32){val unused = x/y;} \
        func main()->i32{return 0;}";
    let safe = SafeConfig::default();
    let ir = generate_eir(source, safe, true).unwrap();
    assert!(ir.contains("fcmp oeq double"), "{ir}");
    assert!(ir.contains("srem i32"), "{ir}");
    assert_eq!(ir.matches(r#"call void @"llvm.trap"()"#).count(), 3, "{ir}");
    let root = tempfile::tempdir().unwrap();
    IrCompiler::init(HOST_TRIPLET)
        .unwrap()
        .emit(ir, &root.path().join("main.obj"))
        .unwrap();

    let project: mlc_builder::project::ProjectFile = toml::from_str(
        "[Safe]\nDivisionByZero = false\n[Project]\nName = \"checks\"\nVersion = \"1.0.0\"\nOutputDir = \"build\"\nTargets = []",
    ).unwrap();
    let disabled = project.safe;
    assert_eq!(
        disabled,
        SafeConfig {
            division_by_zero: false,
            ..safe
        }
    );
    let ir = generate_eir(source, disabled, true).unwrap();
    assert!(!ir.contains("llvm.trap"), "{ir}");
}

#[test]
fn escape_check_uses_signature_and_can_be_disabled() {
    let source = "func bad()->$i32{var x=1;return @x;} func main()->i32{return 0;}";
    let error = generate_eir(source, SafeConfig::default(), false)
        .unwrap_err()
        .to_string();
    assert!(error.contains("Returning a reference"), "{error}");
    let safe = SafeConfig {
        escape_analysis: false,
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
