use super::*;
use mlc_core::ast::{
    AbstractSyntaxTree, Config, Function, config::FileId, symbols::PackageSymbolTable,
};
use mlc_diagnostic::{error::ErrorHandle, warning::WarningHandle};

fn analyze(source: &str, safe: SafeConfig) -> Result<LinearBody, SafetyError> {
    let tokens = mlc_syntax::lexer::tokenize(source).unwrap();
    let (module, errors) = mlc_syntax::parser::parse(&tokens.tokens, source.len());
    assert!(errors.is_empty(), "{errors:?}");
    let config = Config::new(
        FileId::new(0),
        vec![],
        String::new(),
        "test.mml".into(),
        ErrorHandle::new("test.mml".into()),
        WarningHandle::new("test.mml".into()),
    );
    let mut ast = AbstractSyntaxTree::new(config, module.unwrap());
    let mut symbols = PackageSymbolTable::new();
    if source.contains("import std::mem;") {
        let builtin = mlc_core::ast::builtins::BuiltinModule::Mem;
        let mut config = Config::new(
            FileId::new(1),
            vec![],
            builtin.name().into(),
            builtin.name().into(),
            ErrorHandle::new(builtin.name().into()),
            WarningHandle::new(builtin.name().into()),
        );
        config.builtin_module = Some(builtin);
        AbstractSyntaxTree::new(config, builtin.declarations()).export(&mut symbols);
        symbols.set_imports(FileId::new(0), [FileId::new(1)]);
    }
    ast.analysis(&mut symbols);
    assert!(!ast.config.is_poisoned(), "{:?}", ast.config.error_handle());
    let (function, symbol) = ast
        .body
        .iter()
        .filter_map(|item| match item {
            Function::Func(function) => {
                Some((function, symbols.get_function(function.symbol, false)))
            }
            _ => None,
        })
        .find(|(_, symbol)| symbol.name.ends_with("main"))
        .unwrap();
    let mut body = function.eir.as_ref().unwrap().as_ref().clone();
    check(&body, safe, symbol.ret_type, &symbol.params, None, &symbols)?;
    if safe.division_by_zero {
        inject_division_checks(&mut body);
    }
    Ok(body)
}

#[test]
fn division_and_remainder_are_guarded_inside_short_circuit_ranges() {
    let source = "func main(flag:bool, a:i32, b:i32) -> bool {
        return flag && (a / b + a % b > 0);
    }";
    let safe = SafeConfig {
        division_by_zero: false,
        ..SafeConfig::default()
    };
    let unchecked = analyze(source, safe).unwrap();
    let checked = analyze(source, SafeConfig::default()).unwrap();
    assert_eq!(
        checked.instruction_stream().len(),
        unchecked.instruction_stream().len() + 2
    );
    let mut repeated = checked.clone();
    inject_division_checks(&mut repeated);
    assert_eq!(repeated, checked);
    let expression = checked.expressions().next().unwrap();
    let range = checked.range(expression);
    let code = checked.instructions(expression);
    let target = code.iter().find_map(|inst| match inst {
        ExprInst::ShortCircuit { target, .. } => Some(*target),
        _ => None,
    });
    assert_eq!(target, Some(range.end));
    for window in code.windows(2) {
        if let [
            guard,
            ExprInst::Binary {
                right,
                op: Operator::Divide | Operator::Remainder,
                ..
            },
        ] = window
        {
            assert!(matches!(guard, ExprInst::CheckNonZero { divisor, .. } if divisor == right));
        }
    }
}

#[test]
fn moves_follow_branches_and_loop_back_edges() {
    for statements in [
        "if (flag) { consume(p); } return p[0];",
        "while (flag) { consume(p); } return 0;",
    ] {
        let source = format!(
            "func consume(p:res $mut i32) {{}}
            func main(p:res $mut i32, flag:bool) -> i32 {{ {statements} }}"
        );
        let error = analyze(&source, SafeConfig::default()).unwrap_err();
        assert_eq!(error.kind, SafetyErrorKind::UseAfterMove);
        assert!(
            analyze(
                &source,
                SafeConfig {
                    move_check: false,
                    ..SafeConfig::default()
                }
            )
            .is_ok()
        );
    }
}

#[test]
fn moving_a_field_preserves_its_siblings_and_reassignment_restores_it() {
    let source = "unit Pair { pub first:res $mut i32; pub second:res $mut i32; };
        func consume(p:res $mut i32) {}
        func main(p:Pair, replacement:res $mut i32) -> i32 {
            var q:res = p;
            consume(q.first);
            val original = q.second[0];
            q.first = replacement;
            return original + q.first[0];
        }";
    assert!(analyze(source, SafeConfig::default()).is_ok());
    let source = source.replace("q.first = replacement;", "");
    assert_eq!(
        analyze(&source, SafeConfig::default()).unwrap_err().kind,
        SafetyErrorKind::UseAfterMove
    );
}

#[test]
fn escape_check_uses_reference_parameters_or_allocation() {
    let source = "func main() -> $i32 { var local = 0; return @local; }";
    assert_eq!(
        analyze(source, SafeConfig::default()).unwrap_err().kind,
        SafetyErrorKind::ReferenceReturnWithoutSource
    );
    assert!(
        analyze(
            source,
            SafeConfig {
                escape_analysis: false,
                ..SafeConfig::default()
            }
        )
        .is_ok()
    );
    let source = "func main(p:$i32) -> $i32 { return p; }";
    assert!(analyze(source, SafeConfig::default()).is_ok());
    let source = "import std::mem; func main() -> $i32 {
        var p:res = std::mem::alloc<i32>(1);
        return @p[0];
    }";
    assert!(analyze(source, SafeConfig::default()).is_ok());
}

#[test]
fn global_initializers_cannot_move_the_same_binding_twice() {
    use mlc_core::ast::linear::{ExprResult, OperandInput, OperandSource, Transfer, VariableId};

    let span = (0..1).into();
    let ty = TypeIndex::empty();
    let mut initializers = GlobalInitializers::default();
    for target in ["a", "b"] {
        let mut operand = |name: &str, transfer| {
            let id = VariableId {
                name: name.into(),
                ty,
                declaration: span,
                constant: false,
            };
            initializers.body.append_operand(OperandInput {
                source: OperandSource::Result {
                    value: ExprResult::Global { id, span },
                    span,
                },
                target: None,
                transfer,
            })
        };
        let target = operand(target, None);
        let source = operand("source", Some(Transfer::Move { ty }));
        initializers.assignments.push((target, source));
    }
    assert_eq!(
        check_globals(
            &initializers,
            SafeConfig::default(),
            &mlc_core::ast::SymbolTable::new()
        )
        .unwrap_err()
        .kind,
        SafetyErrorKind::UseAfterMove,
    );
}

#[test]
fn loop_can_move_distinct_elements_with_a_proven_advancing_index() {
    let source = "func main(a:[res $mut i32:2], b:[res $mut i32:2], len:u64) {
        var initial:res = a;
        var next:res = b;
        var i:u64 = 0;
        while (i < len) {
            next[i] = initial[i];
            i = i + 1;
        }
    }";
    assert!(analyze(source, SafeConfig::default()).is_ok());
    for invalid in [
        source.replace("i = i + 1;", ""),
        source.replace("initial[i]", "initial[0]"),
        source.replace("i = i + 1;", "next[i] = initial[i]; i = i + 1;"),
        source.replace("var i:u64 = 0;", "var i:u64 = 0; val address = @mut i;"),
        source.replace(
            "i = i + 1;",
            "i = i + 1;\n        }\n        next[0] = initial[0];\n        anonymous {",
        ),
    ] {
        assert_eq!(
            analyze(&invalid, SafeConfig::default()).unwrap_err().kind,
            SafetyErrorKind::UseAfterMove,
            "{invalid}"
        );
    }
}

#[test]
fn resource_growth_can_move_through_a_reference_field() {
    let source = "unit Buffer {
        pub data:res $mut res $mut i32;
        pub length:u64;
    };
    func main(buffer:$mut Buffer, replacement:res $mut res $mut i32) {
        var next:res = replacement;
        var i:u64 = 0;
        while (i < buffer -> length) {
            next[i] = buffer -> data[i];
            i = i + 1;
        }
        buffer -> data = next;
    }";
    assert!(analyze(source, SafeConfig::default()).is_ok());
}
