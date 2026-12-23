use super::*;
use crate::ast::{AnalyzedAst, config::FileId, linear::Transfer, statement::Statement};
use crate::diagnostic::{error::ErrorHandle, warning::WarningHandle};
use crate::parser::TempModule;

fn parse(source: &str) -> TempModule {
    let lexed = crate::lexer::tokenize(source).unwrap();
    let (module, errors) = crate::parser::parse(&lexed.tokens, source.len());
    assert!(errors.is_empty(), "{errors:?}");
    module.unwrap()
}

fn analyze(source: &str) -> AnalyzedAst {
    let config = Config::new(
        FileId::new(1),
        Vec::new(),
        String::new(),
        "gir.mml".into(),
        ErrorHandle::new("gir.mml".into()),
        WarningHandle::new("gir.mml".into()),
    );
    AnalyzedAst::new(config, parse(source))
}

#[test]
fn one_branch_template_specializes_for_both_scalars_and_resources() {
    let source = "unit Owner {pub ptr:res $mut i32;};
        func<T> choose(x:T,y:T,b:bool)->T {if b {return x;} else {return y;}}
        func scalar()->i32 {return choose<i32>(1,2,true);}
        func owned(x:Owner,y:Owner,b:bool)->Owner {return choose<Owner>(x,y,b);}";
    let ast = analyze(source);
    let errors = &ast.config.error_handle().errors;
    assert!(errors.is_empty(), "{errors:?}");
    let instances = &ast.symbols.instances.functions;
    assert_eq!(instances.len(), 2);
    let mut moves = 0;
    for instance in instances.values() {
        assert!(instance.eir.is_ok());
        let Statement::IfBlock(branch) = &instance.body[0] else {
            panic!()
        };
        let target = ast.symbols.functions.get(instance.symbol).ret_type;
        for (arm, expected) in [
            (&branch.then_branch, "x"),
            (branch.else_branch.as_ref().unwrap(), "y"),
        ] {
            let Statement::ReturnBlock(ret) = &arm[0] else {
                panic!()
            };
            let value = ret.value.as_ref().unwrap();
            assert_eq!(value.target, target);
            use crate::ast::linear::{ExprResult, OperandSource};
            let OperandSource::Result {
                value: ExprResult::Variable { id, .. },
                ..
            } = &value.source
            else {
                panic!()
            };
            assert_eq!(id.name, expected);
            let moved = matches!(value.transfer, Some(Transfer::Move { .. }));
            assert_eq!(moved, target.unwrap().has_res(&ast.symbols));
            moves += usize::from(moved);
        }
    }
    assert_eq!(moves, 2);
}

#[test]
fn bad_condition_or_return_is_diagnosed_once_at_specialization() {
    for source in [
        "func<T> f(x:T)->T {if x {return x;} return x;} func use_it()->i32 {return f<i32>(1);}",
        "func<T> f(x:T)->bool {return x;} func use_it()->bool {return f<i32>(1);}",
    ] {
        let ast = analyze(source);
        let errors = &ast.config.error_handle().errors;
        assert_eq!(errors.len(), 1, "{errors:?}");
    }
}

#[test]
fn returning_a_mutable_parameter_preserves_its_slot_and_escape_usage() {
    use crate::diagnostic::warning::Warning;
    // Grouped return expressions exercise the syntax path. Both paths must
    // preserve the source edge and warn only about the unused parameter.
    for returned in ["second", "(second)"] {
        let ast = analyze(&format!(
            "func<T> pick(first:$mut T, second:'$mut T)->'$mut T {{return {returned};}}
             func caller(a:$mut i32,b:'$mut i32)->'$mut i32 {{return pick<i32>(a,b);}}"
        ));
        let errors = &ast.config.error_handle().errors;
        assert!(errors.is_empty(), "{errors:?}");
        let instance = ast.symbols.instances.functions.values().next().unwrap();
        let eir = instance.eir.as_ref().unwrap();
        assert_eq!(eir.contract.edges().collect::<Vec<_>>(), [(1, 0, 0)]);
        let warnings = &ast.config.warning_handle().warnings;
        let names: Vec<_> = warnings
            .iter()
            .filter_map(|w| match &w.warning {
                Warning::PossiblyUnnecessaryMutParameter { name } => Some(name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(names, ["first"]);
    }
}
