use super::*;
use crate::ast::{AnalyzedAst, config::FileId};
use crate::diagnostic::{error::ErrorHandle, warning::WarningHandle};

fn analyze(source: &str, pass: bool) -> AnalyzedAst {
    let tokens = crate::lexer::tokenize(source).unwrap();
    let (module, errors) = crate::parser::parse(&tokens.tokens, source.len());
    assert!(errors.is_empty(), "{errors:?}\n{source}");
    let c = crate::ast::config::GlobalConfig::for_file(
        FileId::new(1),
        vec![],
        String::new(),
        "method".into(),
        ErrorHandle::new("method".into()),
        WarningHandle::new("method".into()),
    );
    let ast = AnalyzedAst::new(c, module.unwrap());

    assert_eq!(
        ast.config.error_handle().is_empty(),
        pass,
        "{:?}\n{source}",
        ast.config.error_handle()
    );
    ast
}
pub(in crate::ast::gsir::verify) fn verify(source: &str, pass: bool) {
    assert!(analyze(source, pass).symbols.instances.functions.is_empty());
}

#[test]
fn only_methods_guaranteed_with_a_common_signature_are_available() {
    for (body, pass) in [
        ("x.read(1);", true),
        ("x.read();", false),
        ("x.read(true);", false),
        ("x.write();", false),
        ("x.other();", false),
    ] {
        verify(
            &format!(
                "generic Reader(S,T)=interface S {{func read($self,n:T)->bool;}};
            generic A(S)=Reader(S,i32)&&interface S {{func write($self);}};
            generic Access(U)=A(U)||Reader(U,i32);
            func<T:Access> run(x:T){{{body}}}"
            ),
            pass,
        );
    }
    verify("generic Access(T)=interface T {func read($self)->bool;} || interface T {func read($self)->i32;};
        func<T:Access> run(x:T){x.read();}",false);
}

#[test]
fn callable_method_checks_a_fixed_pack_before_instantiation() {
    for (call, pass) in [("f(1,true)", true), ("f(1)", false), ("f(true,1)", false)] {
        verify(&format!("import std::meta;
            generic Invoke(F,R,A:std::meta::Types)=interface F {{#[operator(Call)]# func invoke($self,args:A)->R;}};
            func<F:Invoke<bool,i32,bool>> run(f:F)->bool{{return {call};}}"),pass);
    }
}

#[test]
fn operators_need_a_guaranteed_interface_or_a_numeric_proof() {
    for (bound, pass) in [
        ("", false),
        (":Add", true),
        (":Number", true),
        (":Maybe", false),
    ] {
        verify(
            &format!(
                "import std::meta;
            generic Add(S)=interface S {{#[operator(Add)]# func add($self,n:$S)->S;}};
            generic Number(S)=std::meta::is_integer(S)||std::meta::is_float(S);
            generic Maybe(S)=Add(S)||std::meta::copy_able(S);
            func<T{bound}> combine(x:T,y:T)->T{{return x+y;}}"
            ),
            pass,
        );
    }
}

#[test]
fn interface_local_result_keeps_the_declared_capability() {
    for (operation, pass) in [("read", true), ("missing", false)] {
        verify(
            &format!(
                "generic Read(T)=interface T {{func read($self)->i32;}};
            generic Container(S)=interface<R:Read> S {{func get($self)->R;}};
            func<T:Container> run(x:T)->i32{{return x.get().{operation}();}}"
            ),
            pass,
        );
    }
}
#[test]
fn projected_methods_come_from_the_associated_type_only() {
    for (subject, pass) in [("S::Item", true), ("S", false)] {
        verify(
            &format!(
                "generic Read(T)=interface T {{func read($self)->i32;}};
            generic Container(S)=interface S {{using Item;}} && Read({subject});
            func<T:Container> run(x:T::Item)->i32{{return x.read();}}"
            ),
            pass,
        );
    }
}
#[test]
fn primitive_equalities_supply_numeric_capabilities_in_both_directions() {
    for constraint in ["T==i32", "i32==T", "T==i32 || T==f64"] {
        verify(
            &format!(
                "generic Numeric(T)={constraint};
            func<T:Numeric> combine(x:T,y:T)->T{{return x+y;}}"
            ),
            true,
        );
    }
}

#[test]
fn array_index_contract_uses_the_actual_element_and_an_integer_index() {
    for (element, index, result, ok) in [
        ("u8", "u64", "u8", true),
        ("u64", "i32", "u64", true),
        ("u8", "u64", "u64", false),
        ("u8", "bool", "u8", false),
    ] {
        analyze(&format!("generic Indexable(S,V) = interface S {{#[operator(Index)]# func at($self,i:{index})->V;}};
            func<S:Indexable<{result}>> run(x:S,i:{index})->{result}{{return x[i];}}
            func main(){{probe<[{element}:4]>();}}
            func<S:Indexable<{result}>> probe(){{}}"),ok);
    }
}

#[test]
fn stronger_call_receivers_and_numeric_values_can_be_forwarded() {
    let declarations="import std::meta;
        generic Number(T)=std::meta::is_integer(T)||std::meta::is_float(T);
        generic Transfer(T)=std::meta::copy_able(T)&&std::meta::send_able(T);
        generic Shared(F)=interface F {#[operator(Call)]# func invoke($self,n:i32)->bool;};
        generic Exclusive(F)=interface F {#[operator(CallMut)]# func invoke($mut self,n:i32)->bool;};
        generic Once(F)=interface F {#[operator(CallOnce)]# func invoke(self,n:i32)->bool;};";
    for (given, required, pass) in [
        ("Number", "Transfer", true),
        ("Shared", "Exclusive", true),
        ("Exclusive", "Once", true),
        ("Once", "Shared", false),
        ("Exclusive", "Shared", false),
    ] {
        verify(
            &format!(
                "{declarations}
            func<T:{required}> need(x:T){{}}
            func<U:{given}> forward(x:U){{need(x);}}"
            ),
            pass,
        );
    }
}

#[test]
fn a_result_spelled_as_a_requirement_creates_a_local_type() {
    for (operation, pass) in [("read", true), ("missing", false)] {
        verify(
            &format!(
                "generic Read(T,R)=interface T {{func read($self)->R;}};
            generic Container(S)=interface S {{func get($self)->Read<i32>;}};
            func<T:Container> run(x:T)->i32{{return x.get().{operation}();}}"
            ),
            pass,
        );
    }
}

#[test]
fn checking_a_self_projected_call_bound_does_not_invent_a_fixed_args_list() {
    let source="import std::meta;
        generic Invoke(F,R,A:std::meta::Types)=interface F {
            #[operator(Call)]# func invoke($self,args:A)->R;
        };
        unit Forward {}
        impl Forward {
            #[operator(Call)]# pub func invoke($self,args:std::meta::Args)->i32{return 42;}
        }
        func<F:Invoke<std::meta::return_of<F,i32,bool>,i32,bool>> wrap(f:F)->std::meta::return_of<F,i32,bool>{
            return f(1,true);
        }";
    analyze(
        &format!("{source} func main()->i32{{return wrap(Forward{{}});}}"),
        true,
    );
    analyze(
        &format!("{source} func bad(x:std::meta::Tuple<std::meta::args_of<Forward>>){{}}"),
        false,
    );
}
