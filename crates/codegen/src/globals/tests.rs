use mlc_manifest::SOURCE_SUFFIX;

use super::*;
use crate::ast::{AbstractSyntaxTree, config::GlobalConfig};
use mlc_diagnostic::{error::ErrorHandle, warning::WarningHandle};

fn parse(source: &str) -> (AbstractSyntaxTree, PackageSymbolTable) {
    let tokens = crate::lexer::tokenize(source).unwrap();
    let (module, errors) = crate::parser::parse(&tokens.tokens, source.len());
    assert!(errors.is_empty(), "{errors:?}");
    let config = GlobalConfig::for_file(
        FileId::new(1),
        vec![],
        "test".into(),
        format!("globals{}", SOURCE_SUFFIX),
        ErrorHandle::new(format!("globals{}", SOURCE_SUFFIX)),
        WarningHandle::new(format!("globals{}", SOURCE_SUFFIX)),
    );
    let mut ast = AbstractSyntaxTree::new(config, module.unwrap(), Default::default());
    let mut package = PackageSymbolTable::new();
    ast.analysis(&mut package);
    (ast, package)
}

fn generate(source: &str) -> (String, Vec<String>) {
    let (ast, package) = parse(source);
    assert!(!ast.config.is_poisoned(), "{:?}", ast.config.error_handle());
    let mut generator = IrGenerator::new(mlc_manifest::Target::default().triplet().into());
    generator.generate_globals(ast.config.file_id(), &package);
    generator.generate_globals(ast.config.file_id(), &package);
    for function in ast.body {
        generator.generate(&package, function);
    }
    let initializers = generator.global_initializers().to_vec();
    (generator.finish().unwrap(), initializers)
}

fn verify(ir: String, suffix: &str) {
    let compiler =
        crate::llvm::IrCompiler::init(mlc_manifest::Target::default().triplet()).unwrap();
    let path =
        std::env::temp_dir().join(format!("mlc2-globals-{suffix}-{}.obj", std::process::id()));
    compiler.emit(ir, &path).unwrap();
    std::fs::remove_file(path).unwrap();
}

#[test]
fn declaration_indices_and_qualified_names_are_preserved() {
    let (ast, package) =
        parse("global const z = 1; global const a = z+2; global val last = a+3; func main() {}");
    assert!(!ast.config.is_poisoned());
    let symbols = package.file(ast.config.file_id()).unwrap();
    assert_eq!(symbols.globals["z"].0, 0);
    assert_eq!(symbols.globals["a"].0, 1);
    assert_eq!(symbols.globals["last"].0, 2);
    assert_eq!(
        symbols
            .ordered_globals()
            .iter()
            .map(|v| v.name.as_str())
            .collect::<Vec<_>>(),
        vec!["test::z", "test::a", "test::last"]
    );
}

#[test]
fn storage_and_init_are_internal_deduplicated_and_in_source_order() {
    let (ir, initializers) = generate(
        "global val z = read(); global val a = read()+2; global val last = read()+3; func read()->i32{return 1;} func main() { val copy = a; }",
    );
    assert_eq!(initializers, vec![".mlc.init.1"]);
    assert_eq!(
        ir.matches("define internal void @\".mlc.init.1\"").count(),
        1
    );
    for name in ["z", "a", "last"] {
        assert_eq!(
            ir.matches(&format!("@\"test::{name}\" = global")).count(),
            1
        );
    }
    let init = ir[ir.find("define internal void").unwrap()..]
        .split("\n}\n")
        .next()
        .unwrap();
    let z = init.find("ptr @\"test::z\"").unwrap();
    let a = init.find("ptr @\"test::a\"").unwrap();
    let last = init.find("ptr @\"test::last\"").unwrap();
    assert!(z < a && a < last);
    verify(ir, "order");
}

#[test]
fn function_initializer_calls_refs_and_aggregate_writes() {
    let (ir, _) = generate(
        "unit Point { pub x:i32; }; global const count = 1; global val next = read(); global val point = Point{2}; global val array = [1,2]; func read() -> i32 { return count+3; } func main() { val reference = @next; var local = point; local.x = $reference; var data = array; data[0] = local.x; }",
    );
    assert!(ir.contains("call i32"), "{ir}");
    verify(ir, "aggregate");
}

#[test]
fn qualified_global_variable_access_is_rejected_by_frontend() {
    let (ast, _) = parse("global val value = 1; func main() { test::value = 2; }");
    assert!(ast.config.is_poisoned());
}

#[test]
fn global_val_assignment_is_still_rejected_by_frontend() {
    let (ast, _) = parse("global val locked = 1; func main() { locked = 2; }");
    assert!(ast.config.is_poisoned());
}

#[test]
fn empty_file_needs_no_initializer() {
    let (ir, initializers) = generate("func main() {}");
    assert!(initializers.is_empty());
    assert!(!ir.contains(".mlc.init"));
}

#[test]
fn literal_numbers_are_shared_and_deduplicated_across_globals_and_functions() {
    let (ir, _) = generate(
        r#"global val text:str="same";func first()->str{return "same";}func second()->str{return "different";}func main(){var a=first();var b=second();}"#,
    );
    let names: Vec<_> = ir
        .lines()
        .filter(|line| line.contains("private unnamed_addr constant"))
        .map(|line| line.split('"').nth(1).unwrap())
        .collect();
    assert_eq!(names, [".mlc.str.0", ".mlc.str.1"]);
    assert_eq!(ir.matches(r#"c"\73\61\6D\65\00""#).count(), 1);
    verify(ir, "literal-numbers");
}

#[test]
fn parallel_bodies_preserve_module_order_and_literal_references() {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(2)
        .build()
        .unwrap();
    for debug_info in [false, true] {
        let emit = || {
            let (ast, package) = parse(
                r#"
                global val text:str = "global";
                func first()->str { return "first"; }
                func second()->str { return "second"; }
                func third()->str { return "first"; }
                func fourth()->str { return "global"; }
                func fifth()->str { return "third"; }
                func sixth()->str { return "second"; }
                func main() { val a = first(); val b = second(); }
            "#,
            );
            assert!(!ast.config.is_poisoned(), "{:?}", ast.config.error_handle());
            let mut generator = IrGenerator::with_config(
                mlc_manifest::Target::default().triplet().into(),
                crate::CodegenConfig {
                    debug_info,
                    optimized: false,
                },
            );
            generator.generate_globals(ast.config.file_id(), &package);
            generator.generate_module_bodies(&package, ast.body, false);
            generator.finish().unwrap()
        };
        let serial = emit();
        let parallel = pool.install(emit);
        assert_eq!(serial, parallel);
        verify(parallel, "parallel-literals");
    }
}

#[test]
fn static_forward_chain_needs_no_runtime_stores() {
    let (ir, inits) =
        generate("global val a = b+2; global const b = c+1; global const c = 3; func main() {}");
    assert!(inits.is_empty(), "{ir}");
    assert!(ir.contains(r#"@"test::b" = constant i32 4,"#), "{ir}");
    assert!(ir.contains(r#"@"test::a" = global i32 6,"#), "{ir}");
    verify(ir, "forward");
}
#[test]
fn cycles_and_dynamic_forward_reads_are_rejected() {
    for src in [
        "global const a=b; global const b=a;",
        "global val a=b; global val b=f(); func f()->i32{return 1;}",
    ] {
        assert!(parse(src).0.config.is_poisoned());
    }
}
