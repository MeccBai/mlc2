use super::*;
use crate::ast::ops::*;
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
    let config = crate::ast::config::GlobalConfig::for_file(
        FileId::new(1),
        Vec::new(),
        String::new(),
        "gsir.mml".into(),
        ErrorHandle::new("gsir.mml".into()),
        WarningHandle::new("gsir.mml".into()),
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
        assert!(instance.elir.is_ok());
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
    // Grouped operands need expression resolution. Both paths must
    // preserve the source edge and warn only about the unused parameter.
    for returned in ["second", "(second)"] {
        let ast = analyze(&format!(
            "func<T> pick(first:$mut T, second:'$mut T)->'$mut T {{return {returned};}}
             func caller(a:$mut i32,b:'$mut i32)->'$mut i32 {{return pick<i32>(a,b);}}"
        ));
        let errors = &ast.config.error_handle().errors;
        assert!(errors.is_empty(), "{errors:?}");
        let instance = ast.symbols.instances.functions.values().next().unwrap();
        let elir = instance.elir.as_ref().unwrap();
        assert_eq!(elir.contract.edges().collect::<Vec<_>>(), [(1, 0, 0)]);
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

#[test]
fn local_bindings_calls_loops_and_assignments_flow_into_concrete_elir() {
    let ast = analyze(
        "func<T> pass(x:T)->T {return x;}
         func<T> work(x:T, n:i32)->T {
             var i = 0;
             var result:T = pass<T>(x);
             while i < n {
                 i += 1;
                 if i == 2 {continue;}
                 val next = pass<T>(result);
                 result = next;
             }
             return result;
         }
         func caller()->i32 {return work<i32>(3,4);}",
    );
    let errors = &ast.config.error_handle().errors;
    assert!(errors.is_empty(), "{errors:?}");
    let instance = ast
        .symbols
        .instances
        .functions
        .values()
        .find(|instance| {
            instance
                .body
                .iter()
                .any(|stmt| matches!(stmt, Statement::WhileBlock(_)))
        })
        .unwrap();
    assert_eq!(instance.elir.as_ref().unwrap().calls().count(), 2);
    let Statement::ReturnBlock(ret) = instance.body.last().unwrap() else {
        panic!()
    };
    let crate::ast::linear::OperandSource::Result {
        value: crate::ast::linear::ExprResult::Variable { id, .. },
        ..
    } = &ret.value.as_ref().unwrap().source
    else {
        panic!()
    };
    assert_eq!(id.name, "result");
}

#[test]
fn invalid_locals_and_unbound_names_are_checked_by_the_normal_resolver() {
    for inner in [
        "if flag {val y=x;} return y;",
        "val y=missing;return y;",
        "if flag {break;}return x;",
    ] {
        let ast = analyze(&format!(
            "func<T> test(x:T, flag:bool)->T {{{inner}}}
             func caller()->i32 {{return test<i32>(3,true);}}"
        ));
        let errors = &ast.config.error_handle().errors;
        assert_eq!(errors.len(), 1, "{inner}: {errors:?}");
    }
}

#[test]
fn void_calls_are_forwarded_and_not_dropped() {
    let ast = analyze(
        "import std::meta;
         generic Scalar(T) = T == i32 && std::meta::copy_able(T);
         func sink(x:i32) {}
         func<T:Scalar> call(x:T) { sink(x);return sink(x); }
         func caller() {call<i32>(1);}",
    );
    let errors = &ast.config.error_handle().errors;
    assert!(errors.is_empty(), "{errors:?}");
    let instance = ast.symbols.instances.functions.values().next().unwrap();
    assert_eq!(instance.elir.as_ref().unwrap().calls().count(), 2);
}

#[test]
fn unused_templates_validate_opaque_types_without_instantiation() {
    for source in [
        "func<T> field(v:T) {val x=v.value;}",
        "func<T> convert(v:T)->bool {return v;}",
        "func<T> flag(v:T) {if v {return;}}",
        "func<T,U> convert(v:T)->U {return v;}",
        "func<I> missing(v:I::Item){}",
        "func<T> missing(x:T){val a:Missing=x;}",
        "func<T> missing(x:T){val a:T::Item=x;}",
        "func<T> sum(v:T) {val y=v+v;}",
        "unit Box<T>{ pub value:T; }
         func<T> twice(x:Box<T>)->Box<T> { val a:Box<T> = x; val b = a; return a; }",
        "unit Box<T>{ pub value:T; }
         func<T> missing(x:Box<T>) { val a:Box<T> = x; a.not_present(); }",
    ] {
        let ast = analyze(source);
        assert!(ast.config.is_poisoned(), "{source}");
        assert!(ast.symbols.instances.functions.is_empty());
    }
}

#[test]
fn owner_requirements_and_method_requirements_are_both_in_scope() {
    let ast = analyze(
        "generic Read(T)=interface T {func read($self)->i32;};
        generic Clear(T)=interface T {func clear($mut self);};
        unit Box<T:Read>{ pub value:T; }
        Box<X>::func<X:Clear> reset($mut self, var x:X)->i32 {
            val old=x.read();
            x.clear();
            return old;
        }",
    );
    assert!(!ast.config.is_poisoned(), "{:?}", ast.config.error_handle());
    assert!(ast.symbols.instances.interfaces.is_empty());
}

#[test]
fn const_parameter_signatures_keep_their_lexical_bindings() {
    let ast = analyze("func<const N:u64> pick(x:u64)->u64 {return x+N;}");
    assert!(!ast.config.is_poisoned(), "{:?}", ast.config.error_handle());
    assert!(ast.symbols.instances.functions.is_empty());
}
