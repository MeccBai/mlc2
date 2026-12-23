use mlc_semantic::ast::{
    config::{FileId, GlobalConfig},
    linear::{Callee, ConstantData, OperandInput, OperandSource, Stmt},
    symbols::PackageSymbolTable,
    types::base_type::DataType,
};
use mlc_diagnostic::{error::ErrorHandle, warning::WarningHandle};

use super::*;

fn analyze(
    package: &mut PackageSymbolTable,
    file: usize,
    namespace: &str,
    source: &str,
) -> AbstractSyntaxTree {
    let lexed = mlc_syntax::lexer::tokenize(source).unwrap();
    let (module, errors) = mlc_syntax::parser::parse(&lexed.tokens, source.len());
    assert!(errors.is_empty(), "{errors:?}");
    let path = format!("{namespace}.mml");
    let config = GlobalConfig::for_file(
        FileId::from_target(file),
        vec![],
        namespace.into(),
        path.clone(),
        ErrorHandle::new(path.clone()),
        WarningHandle::new(path),
    );
    let mut ast = AbstractSyntaxTree::new(config, module.unwrap(), Default::default());
    ast.analysis(package);
    assert!(!ast.config.is_poisoned(), "{:?}", ast.config.error_handle());
    ast
}

fn function<'a>(
    module: &'a AbstractSyntaxTree,
    symbols: &PackageSymbolTable,
    name: &str,
) -> &'a Function {
    module
        .body
        .iter()
        .find(|function| match function {
            Function::Func(function) => symbols
                .get_function(function.symbol, false)
                .name
                .ends_with(name),
            Function::Interface(_) => false,
        })
        .unwrap()
}

fn scalar(symbols: &PackageSymbolTable, value: &str) -> ConstantData {
    ConstantData::Scalar(ConstValue {
        value: value.into(),
        ty: symbols
            .file(FileId::from_target(0))
            .unwrap()
            .get_base(DataType::Integer, 32, true),
    })
}

#[test]
fn executes_local_calls_loops_and_scalar_updates() {
    let mut package = PackageSymbolTable::new();
    let module = analyze(
        &mut package,
        0,
        "test",
        r#"
        func square(value:i32)->i32 { return value * value; }
        func main(count:i32)->i32 {
            var i = 0;
            var sum = 0;
            while (i < count) {
                sum += square(i);
                i += 1;
            }
            return sum;
        }
    "#,
    );
    let symbols = &package;
    let main = function(&module, symbols, "main");
    let result = Interpreter::new(&module, symbols).execute(main, &[scalar(symbols, "5")]);
    assert_eq!(result, Ok(Some(scalar(symbols, "30"))));
}

#[test]
fn folds_one_expression_and_preserves_short_circuit() {
    let mut package = PackageSymbolTable::new();
    let module = analyze(
        &mut package,
        0,
        "test",
        r#"
        func bomb(divisor:i32)->bool { return 1 / divisor > 0; }
        func main()->bool { return false && bomb(0); }
        func dynamic(value:i32)->i32 { return value + 2; }
    "#,
    );
    let symbols = &package;
    let interpreter = Interpreter::new(&module, symbols);
    let main = function(&module, symbols, "main").elir().unwrap();
    let [Stmt::Return(Some(expression))] = main.statements() else {
        panic!("{main:?}")
    };
    let result = interpreter.fold(main, *expression).unwrap();
    let ConstantData::Scalar(literal) = result else {
        panic!("{result:?}")
    };
    assert_eq!(literal.value, "false");

    let body = function(&module, symbols, "dynamic").elir().unwrap();
    let [Stmt::Return(Some(expression))] = body.statements() else {
        panic!("{body:?}")
    };
    assert!(matches!(
        interpreter.fold(body, *expression),
        Err(EvalError::Unsupported(_))
    ));
}

#[test]
fn updates_array_places_through_local_references_and_runs_string_builtins() {
    let mut package = PackageSymbolTable::new();
    let module = analyze(
        &mut package,
        0,
        "test",
        r#"
        func bump(value:$mut i32) { $value += 1; }
        func main(value:i32)->i32 {
            var storage:[i32:3] = [value, 4];
            bump(@mut storage[0]);
            return storage[0] + storage[2] + cast<i32>(str::len("abc"));
        }
    "#,
    );
    let symbols = &package;
    let main = function(&module, symbols, "main");
    let result = Interpreter::new(&module, symbols).execute(main, &[scalar(symbols, "5")]);
    assert_eq!(result, Ok(Some(scalar(symbols, "9"))));
}

#[test]
fn string_operations_preserve_byte_offsets_and_reject_bad_views() {
    let mut package = PackageSymbolTable::new();
    let module = analyze(
        &mut package,
        0,
        "test",
        r#"
        func verify(text:str)->i32 {
            var tail = str::view(text,1,3);
            if(str::eq(tail,"中")){return cast<i32>(str::at(tail,0));}
            return 0;
        }
        func invalid(text:str)->str { return str::view(text,1,1); }
        "#,
    );
    let interpreter = Interpreter::new(&module, &package);
    assert_eq!(
        interpreter.execute(
            function(&module, &package, "verify"),
            &[ConstantData::String("a中".into())],
        ),
        Ok(Some(scalar(&package, "228")))
    );
    assert!(matches!(
        interpreter.execute(
            function(&module, &package, "invalid"),
            &[ConstantData::String("中".into())],
        ),
        Err(EvalError::Undefined(_))
    ));
}

#[test]
fn matches_a_borrowed_union_and_retains_payload_mutation() {
    let mut package = PackageSymbolTable::new();
    let module = analyze(
        &mut package,
        0,
        "test",
        r#"
        union Box = i32 | i64;
        func main(value:i32)->i32 {
            var item = Box{value};
            match (payload=@mut item) { i32 => { $payload += 1; }, i64 => {} }
            match (payload=@item) { i32 => { return $payload; }, i64 => { return 0; } }
        }
    "#,
    );
    let symbols = &package;
    let main = function(&module, symbols, "main");
    let result = Interpreter::new(&module, symbols).execute(main, &[scalar(symbols, "5")]);
    assert_eq!(result, Ok(Some(scalar(symbols, "6"))));
}

#[test]
fn rejects_other_modules_and_c_abi_even_when_the_function_has_a_body() {
    let mut package = PackageSymbolTable::new();
    let module = analyze(
        &mut package,
        0,
        "test",
        r#"
        #[c_abi]# func cfun()->i32 { return 2; }
        func main()->i32 { return cfun(); }
    "#,
    );
    let other = analyze(&mut package, 1, "other", "func other()->i32 { return 1; }");
    let symbols = &package;
    let interpreter = Interpreter::new(&module, symbols);
    assert_eq!(
        interpreter.execute(function(&module, symbols, "main"), &[]),
        Err(EvalError::ExternalCall)
    );
    assert_eq!(
        interpreter.execute(&other.body[0], &[]),
        Err(EvalError::ExternalCall)
    );

    let Function::Func(other) = &other.body[0] else {
        unreachable!()
    };
    let mut body = LinearBody::default();
    let expression = body.append_operand(OperandInput {
        source: OperandSource::Call {
            result_type: Some(symbols.file(FileId::from_target(0)).unwrap().get_base(
                DataType::Integer,
                32,
                true,
            )),
            callee: Callee::Function(other.symbol),
            values: vec![],
            pipeline: false,
            span: (0..0).into(),
        },
        target: None,
        transfer: None,
    });
    assert_eq!(
        interpreter.fold(&body, expression),
        Err(EvalError::ExternalCall)
    );
}

#[test]
fn bounds_recursion_and_reports_zero_division() {
    let mut package = PackageSymbolTable::new();
    let module = analyze(
        &mut package,
        0,
        "test",
        r#"
        func runaway(value:i32)->i32 { return runaway(value); }
        func div(value:i32)->i32 { return 1 / value; }
    "#,
    );
    let symbols = &package;
    let interpreter = Interpreter::new(&module, symbols);
    let zero = [scalar(symbols, "0")];
    assert_eq!(
        interpreter.execute(function(&module, symbols, "runaway"), &zero),
        Err(EvalError::BudgetExceeded)
    );
    assert_eq!(
        interpreter.execute(function(&module, symbols, "div"), &zero),
        Err(EvalError::Undefined("division by zero"))
    );
}
