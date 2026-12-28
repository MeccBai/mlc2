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
fn uninstantiated_aggregate_ownership_depends_on_the_concrete_element() {
    let ast = analyze("unit Box<T>{ pub value:T; }
         func<T> twice(x:Box<T>)->Box<T> { val a:Box<T> = x; val b = a; return a; }");
    assert!(!ast.config.is_poisoned());
    assert!(ast.symbols.instances.functions.is_empty());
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
        impl Box<X> { func<X:Clear> reset($mut self, var x:X)->i32 {
            val old=x.read();
            x.clear();
            return old;
        } }",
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

fn assert_single_gsir(ast: &AnalyzedAst) {
    let templates = &ast.symbols.function_templates;
    assert_eq!(templates.len(), 1);
    assert!(templates.values().next().unwrap().gsir().is_some());
}

#[test]
fn structured_loop_carries_environment_and_outer_bindings_into_match_arms() {
    let source = concat!(
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/iterator.mml"
        )),
        "generic Cursor(I) = interface I {
             func has_next($self)->bool;
             func to_next($mut self);
             func get_value($mut self)->i32;
         };
         func read(env key:i32)->i32 { return key; }
         func<I:Cursor> sum(it:I, seed:i32)->i32 {
             var total = seed;
             for item in it {
                 anonymous env(key=item) {
                     match item {
                         0 => { continue; },
                         1 => { val n = read(); total += n; },
                         _ => { val n = seed; total = n; break; }
                     }
                 }
             }
             return total;
         }
         func caller()->i32 { return sum<TestRange>(test_range(0,4),5); }"
    );
    let ast = analyze(source);
    assert!(!ast.config.is_poisoned(), "{:?}", ast.config.error_handle());
    assert_single_gsir(&ast);
    let instance = ast.symbols.instances.functions.values().next().unwrap();
    assert!(instance.elir.is_ok());
    let Statement::ForBlock(loop_body) = &instance.body[1] else {
        panic!("expected for");
    };
    let Some(Statement::AnonymousBlock(env)) = loop_body.stmts.last() else {
        panic!("expected environment within loop");
    };
    let Some(Statement::MatchBlock(selection)) = env.statements.last() else {
        panic!("expected match inside environment");
    };
    assert!(matches!(
        selection.branches[0].1.as_slice(),
        [Statement::Continue]
    ));
    assert!(matches!(
        selection.branches[2].1.last(),
        Some(Statement::Break)
    ));
}

#[test]
fn structured_variant_arms_bind_distinct_payloads_and_capture_the_fallback() {
    let ast = analyze(
        "unit End {};
         union Step<T> = T | End;
         func<T> take(input:Step<T>, fallback:T)->T {
             match item = input {
                 T => { return item; },
                 End => { anonymous { return fallback; } }
             }
         }
         func first(x:Step<i32>)->i32 { return take<i32>(x,1); }
         func second(x:Step<bool>)->bool { return take<bool>(x,false); }",
    );
    assert!(!ast.config.is_poisoned(), "{:?}", ast.config.error_handle());
    assert_single_gsir(&ast);
    assert_eq!(ast.symbols.instances.functions.len(), 2);
    for instance in ast.symbols.instances.functions.values() {
        assert!(instance.elir.is_ok());
        let Statement::VariantMatch(selection) = &instance.body[0] else {
            panic!("expected variant match");
        };
        assert!(selection.owned);
        let (_, item, arm) = &selection.branches[0];
        let (_, end, _) = &selection.branches[1];
        assert_ne!(item.var_type, end.var_type);
        assert_eq!(
            Some(item.var_type),
            ast.symbols.functions.get(instance.symbol).ret_type
        );
        let Statement::ReturnBlock(ret) = &arm[0] else {
            panic!("expected return of payload");
        };
        use crate::ast::linear::{ExprResult, OperandSource};
        let OperandSource::Result {
            value: ExprResult::Variable { id, .. },
            ..
        } = &ret.value.as_ref().unwrap().source
        else {
            panic!("expected bound payload");
        };
        assert_eq!(id.name, item.name);
        assert_eq!(id.declaration, item.declaration_span);
        assert_eq!(id.ty, item.var_type);
    }
}

#[test]
fn unused_structured_bodies_check_nested_bindings_before_specialization() {
    for source in [
        "generic Cursor(I,T) = interface I {
             func has_next($self)->bool;
             func to_next($mut self);
             func get_value($mut self)->T;
         };
         func<I:Cursor<T>,T> walk(it:I) { for x in it { x.missing(); } }",
        "unit End {}; union Step<T> = T | End;
         func<T> read(input:Step<T>) { match x = input { T=>{ x.missing(); }, End=>{} } }",
        "func<T> capture(value:T) { anonymous env(key=value.missing()) {} }",
        "func<T> nested(value:T) {
             anonymous env(key=1) { match 0 { 0=>{ value.missing(); }, _=>{} } }
         }",
    ] {
        let ast = analyze(source);
        assert_single_gsir(&ast);
        assert!(ast.symbols.instances.functions.is_empty());
        let errors = ast.config.error_handle();
        assert!(
            format!("{errors:?}").contains("requires method `missing`"),
            "{source}\n{errors:?}"
        );
    }
}

#[test]
fn specialization_does_not_leak_environment_bindings_into_sibling_scopes() {
    use crate::diagnostic::error::{CompileError, IllegalUseError};
    let ast = analyze(
        "func read(env key:i32)->i32 { return key; }
         func<T> nested(x:T, n:i32) {
             anonymous env(key=n) { read(); }
             anonymous { read(); }
         }
         func caller() { nested<i32>(1,2); }",
    );
    assert_single_gsir(&ast);
    let errors = ast.config.error_handle();
    assert_eq!(errors.errors.len(), 1, "{errors:?}");
    assert!(matches!(
        errors.first_error(),
        Some(CompileError::IllegalUse(IllegalUseError::MissingEnvironment { name })) if name == "key"
    ));
}

#[test]
fn symbolic_value_branches_reuse_the_template_across_distinct_return_types() {
    let ast = analyze(
        "func<T> choose(flag:bool, n:i32, a:T, b:T, c:T)->T {
             return if flag { val item = a; item } else {
                 match n {
                     0 => { val item = b; item },
                     _ => anonymous { val item = c; item }
                 }
             };
         }
         func number()->i32 { return choose(true,0,1,2,3); }
         func boolean()->bool { return choose(false,1,true,false,true); }",
    );
    assert!(!ast.config.is_poisoned(), "{:?}", ast.config.error_handle());
    assert_single_gsir(&ast);
    let instances = &ast.symbols.instances.functions;
    assert_eq!(instances.len(), 2);
    let mut returns = Vec::new();
    for instance in instances.values() {
        assert!(instance.elir.is_ok());
        let Statement::ReturnBlock(ret) = instance.body.last().unwrap() else {
            panic!("expected a return of a branch value");
        };
        let ty = ast.symbols.functions.get(instance.symbol).ret_type.unwrap();
        assert_eq!(ret.value.as_ref().unwrap().target, Some(ty));
        returns.push(ty);
    }
    assert_ne!(returns[0], returns[1]);
}

#[test]
fn symbolic_assignment_evaluates_the_index_once_and_keeps_local_calls_indirect() {
    use crate::ast::linear::Callee;
    let source = "func index()->i32 { return 0; }
        func inc(x:i32)->i32 { return x+1; }
        func<T> update(f:func(T)->i32, x:T)->i32 {
            val callback = f;
            var items = [1,2];
            items[index()] += callback((x));
            return items[0];
        }
        func caller()->i32 { return update(function_get(inc), 3); }";
    let ast = analyze(source);
    assert!(!ast.config.is_poisoned(), "{:?}", ast.config.error_handle());
    assert_single_gsir(&ast);
    let instance = ast.symbols.instances.functions.values().next().unwrap();
    let calls = instance.elir.as_ref().unwrap().calls().collect::<Vec<_>>();
    assert_eq!(calls.len(), 2);
    assert!(matches!(calls[0].callee, Callee::Function(_)));
    assert!(matches!(calls[1].callee, Callee::Indirect { .. }));
    assert_eq!(&source[calls[0].span.into_range()], "index()");
    assert_eq!(&source[calls[1].span.into_range()], "callback((x))");
}

#[test]
fn symbolic_associated_call_infers_its_owner_inside_a_nested_initializer() {
    use crate::ast::linear::Callee;
    let ast = analyze(
        "unit Box<T> { pub item:T; }
         impl Box<T> {
             func make(item:T)->Box<T> { return Box<T>{item}; }
         }
         unit Outer<T> { pub inner:Box<T>; }
         func<T> wrap(item:T)->Outer<T> { return Outer { Box::make(item) }; }
         func number()->Outer<i32> { return wrap(7); }
         func boolean()->Outer<bool> { return wrap(true); }",
    );
    assert!(!ast.config.is_poisoned(), "{:?}", ast.config.error_handle());
    assert_single_gsir(&ast);
    assert_eq!(ast.symbols.instances.functions.len(), 2);
    assert_eq!(ast.symbols.instances.interfaces.len(), 2);
    for instance in ast.symbols.instances.functions.values() {
        let call = instance.elir.as_ref().unwrap().calls().next().unwrap();
        assert!(matches!(call.callee, Callee::Interface(_)));
        let ty = ast.symbols.functions.get(instance.symbol).ret_type.unwrap();
        let crate::ast::types::CompileType::Unit(outer) = ast.symbols.types.get(ty) else {
            panic!("expected an instantiated outer unit");
        };
        assert_eq!(call.result_type, Some(outer.members[0].member_type));
    }
}

#[test]
fn unused_symbolic_expressions_check_nested_operands_and_keep_the_error_span() {
    use crate::diagnostic::error::{CompileError, ErrorInfo, ResolveError};
    for expression in [
        "val a = [1, missing()];",
        "var a = [1, 2]; a[missing()] = 0;",
        "val a = if flag { x } else { missing() };",
        "val a = match n { 0=>x, _=>anonymous { missing() } };",
        "val a = callback(missing());",
    ] {
        let source =
            format!("func<T> probe(x:T, flag:bool, n:i32, callback:func(T)->T) {{ {expression} }}");
        let ast = analyze(&source);
        assert_single_gsir(&ast);
        assert!(ast.symbols.instances.functions.is_empty());
        let start = source.find("missing()").unwrap();
        let expected = ErrorInfo::new(
            CompileError::Resolve(ResolveError::UnknownFunction),
            (start..start + "missing()".len()).into(),
        );
        let errors = &ast.config.error_handle().errors;
        assert_eq!(errors.len(), 1, "{expression}: {errors:?}");
        assert!(errors.contains(&expected), "{expression}: {errors:?}");
    }
}

#[test]
fn syntax_and_gsir_propagate_the_same_targets_into_value_branches() {
    use crate::ast::{Function, linear::LinearBody};

    // The calls have no arguments. Only the surrounding array or the unique
    // union candidate can supply the missing type, including inside a branch.
    for (declarations, result, expression, count) in [
        (
            "generic Int(T) = T == i32;
             func<T:Int> make()->T { return 42; }",
            "[i32:2]",
            "if flag { [make(), 1] } else { [2, make()] }",
            2,
        ),
        (
            "generic Int(T) = T == i32;
             unit Box<T:Int> { pub value:T; }
             impl Box<T> {
                 pub func new()->Box<T> { return Box<T>{42}; }
             }
             union One = Box<i32> | bool;",
            "One",
            "if flag { One { Box::new() } } else { One { false } }",
            1,
        ),
    ] {
        let source = format!(
            "{declarations}
             func plain(flag:bool)->{result} {{ return {expression}; }}
             func<T> bound(flag:bool, marker:T)->{result} {{ return {expression}; }}
             func caller()->{result} {{ return bound(true, 0); }}"
        );
        let ast = analyze(&source);
        assert!(
            !ast.config.is_poisoned(),
            "{source}\n{:?}",
            ast.config.error_handle()
        );
        assert!(
            ast.symbols
                .function_templates
                .values()
                .all(|template| template.gsir().is_some())
        );
        let plain = ast
            .body
            .iter()
            .find_map(|f| match f {
                Function::Func(f) if ast.symbols.functions.get(f.symbol).name == "plain" => Some(f),
                _ => None,
            })
            .unwrap();
        let bound = ast
            .symbols
            .instances
            .functions
            .values()
            .find(|f| {
                ast.symbols.functions.get(f.symbol).ret_type
                    == ast.symbols.functions.get(plain.symbol).ret_type
            })
            .unwrap();
        let calls = |body: &LinearBody| {
            body.calls()
                .map(|c| {
                    (
                        c.callee.clone(),
                        c.result_type,
                        &source[c.span.into_range()],
                    )
                })
                .collect::<Vec<_>>()
        };
        let expected = calls(plain.elir.as_ref().unwrap());
        assert_eq!(expected.len(), count);
        assert_eq!(calls(bound.elir.as_ref().unwrap()), expected);
    }
}
mod aggregate;
mod aliases;
mod atomic;
mod builtin;
mod callback;
mod calls;
mod numeric;
mod proof;
mod structure;
mod tuple;
mod union;

#[test]
fn if_variant_lowering_preserves_generic_payload_and_default() {
    let ast = analyze(
        "unit End {};
         union Step<T> = T | End;
         func<T> take(input:Step<T>, fallback:T)->T {
             if val item:T = input { return item; } else { return fallback; }
         }
         func first(x:Step<i32>)->i32 { return take<i32>(x,1); }",
    );
    assert!(!ast.config.is_poisoned(), "{:?}", ast.config.error_handle());
    let instance = ast.symbols.instances.functions.values().next().unwrap();
    let Statement::VariantMatch(selection) = &instance.body[0] else {
        panic!("expected variant match");
    };
    assert!(selection.owned);
    assert_eq!(selection.branches.len(), 1);
    assert!(selection.default.is_some());
    assert!(instance.elir.is_ok());
}

#[test]
fn if_variant_scopes_and_write_permissions() {
    let check = |body: &str| {
        analyze(&format!(
            "union U = i32 | bool;
             func main() {{var u:U=1; {body}}}"
        ))
        .config
        .is_poisoned()
    };
    for body in [
        "if val x:i32=u {x=2;}",
        "if var x:i32=@u {$x=2;}",
        "if val x:i32=@mut u {x=@mut u;}",
        "if var x:i32=u {} else {x=2;}",
        "if var x:i32=u {} x=2;",
        "if val x:f64=u {}",
        "if val x:i32=1 {}",
    ] {
        assert!(check(body), "{body}");
    }
    for body in [
        "if var x:i32=u {x=2;}",
        "if val x:i32=@mut u {$x=2;}",
        "if false {} else if val x:i32=u {} else if true {}",
    ] {
        assert!(!check(body), "{body}");
    }
}
