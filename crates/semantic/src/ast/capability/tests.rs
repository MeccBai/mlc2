use crate::ast::{AnalyzedAst, config::FileId};
use crate::diagnostic::{error::ErrorHandle, warning::WarningHandle};

fn analyze(source: &str, valid: bool) -> AnalyzedAst {
    let tokens = crate::lexer::tokenize(source).unwrap();
    let (module, errors) = crate::parser::parse(&tokens.tokens, source.len());
    assert!(errors.is_empty(), "{errors:?}\n{source}");
    let config = crate::ast::config::GlobalConfig::for_file(
        FileId::new(1),
        vec![],
        String::new(),
        "test".into(),
        ErrorHandle::new("test".into()),
        WarningHandle::new("test".into()),
    );
    let ast = AnalyzedAst::new(config, module.unwrap());
    assert_eq!(
        ast.config.error_handle().is_empty(),
        valid,
        "{:?}\n{source}",
        ast.config.error_handle()
    );
    ast
}

#[test]
fn disjunction_preserves_only_shared_signatures_and_tries_alternatives() {
    let ast = analyze(
        "generic A(T) = interface T { func get($self)->i32; func extra($self); };
        generic B(U) = interface U {func get($self)->i32;};
        generic C(X) = A(X) || B(X);
        unit Item {} impl Item { pub func get($self)->i32 {return 7;} }
        func<T:C> verify(x:T){}
        func main(){verify(Item{});}",
        true,
    );
    let summary = |name: &str| {
        ast.symbols
            .capabilities
            .values()
            .find(|d| d.syntax.name == name)
            .unwrap()
            .summary
            .as_ref()
            .unwrap()
    };
    let c = summary("C");
    assert!(c.method("get"));
    assert!(!c.method("extra"));
    assert_eq!(c.may.len(), 2);
    assert!(c.contains(summary("B")));
    assert!(!c.contains(summary("A")));
}
#[test]
fn public_associated_type_and_projection_order_are_required() {
    for (visibility, ty, ok) in [
        ("pub", "i32", true),
        ("", "i32", false),
        ("pub", "bool", false),
    ] {
        analyze(
            &format!(
                "generic Good(T) = interface T {{ using Item; }} && T::Item == i32;
        unit A {{ {visibility} using Item={ty}; }}
        func<T:Good> verify(x:T){{}} func main(){{verify(A{{}});}}"
            ),
            ok,
        );
    }
    analyze(
        "generic Bad(T) = T::Item == i32 && interface T { using Item; };",
        false,
    );
}
#[test]
fn local_types_must_match_every_occurrence_and_its_bound() {
    for (output, input, ok) in [
        ("i32", "i32", true),
        ("i32", "bool", false),
        ("bool", "bool", false),
    ] {
        let value = if output == "bool" { "true" } else { "1" };
        analyze(
            &format!(
                "import std::meta;
        generic Number(T) = std::meta::is_integer(T) || std::meta::is_float(T);
        generic Pair(T) = interface<R:Number> T {{func get($self)->R; func set($mut self,v:R);}};
        unit A {{}} impl A {{ pub func get($self)->{output}{{return {value};}} }}
        impl A {{
            pub func set($mut self,v:{input}){{}}
        }}
        func<T:Pair> verify(x:T){{}} func main(){{verify(A{{}});}}"
            ),
            ok,
        );
    }
}
#[test]
fn all_visits_private_members_but_accepts_empty_unit() {
    for (body, ok) in [("", true), ("x:i32;", true), ("x:i32;y:bool;", false)] {
        analyze(
            &format!(
                "import std::meta;
        generic Number(T)=std::meta::is_integer(T);
        generic Numbers(T)=all(std::meta::members_of<T>(),Number);
        unit A {{ {body} }} func<T:Numbers> verify(){{}} func main(){{verify<A>();}}"
            ),
            ok,
        );
    }
}
#[test]
fn active_is_not_proof_and_conflicting_requirements_are_rejected() {
    analyze("generic A(T)=B(T);generic B(T)=A(T);", false);
    analyze(
        "generic A(T)=interface T {func get($self)->i32;} && interface T {func get($self)->bool;};",
        false,
    );
}
#[test]
fn numeric_operators_have_no_named_method_requirement() {
    for (ty, ok) in [("i32", true), ("f64", true), ("bool", false)] {
        analyze(
            &format!(
                "generic Add(T)=interface T {{#[operator(Add)]# func add($self,other:$T)->T;}};
            func<T:Add> verify(){{}} func main(){{verify<{ty}>();}}"
            ),
            ok,
        );
    }
}
#[test]
fn interface_source_contract_is_directional() {
    for (source, ok) in [("a", true), ("b", false)] {
        let a = if source == "a" { "'" } else { "" };
        let b = if source == "b" { "'" } else { "" };
        analyze(
            &format!(
                "generic Get(T)=interface T {{func get($self,a:'$i32,b:$i32)->'$i32;}};
        unit A {{}} impl A {{ pub func get($self,a:{a}$i32,b:{b}$i32)->'$i32 {{return {source};}} }}
        func<T:Get> verify(){{}} func main(){{verify<A>();}}"
            ),
            ok,
        );
    }
}

#[test]
fn callable_checks_pack_elements_and_self_sources_on_function_pointers() {
    for (bound, ok) in [
        ("Call<i32,i32,bool>", true),
        ("Call<bool,i32,bool>", false),
        ("Call<i32,bool,i32>", false),
        ("'Call<i32,i32,bool>", false),
    ] {
        analyze(
            &format!(
                "import std::meta;
            generic Call(F,R,Args:std::meta::Types)=interface F {{
                #[operator(Call)]# func call($self,args:Args)->R;
            }};
            func<T:{bound}> verify(f:T){{}}
            func first(x:i32,y:bool)->i32{{return x;}}
            func main(){{verify(function_get(first));}}"
            ),
            ok,
        );
    }
}

#[test]
fn all_accepts_forwarded_type_packs_and_predicate_arguments() {
    for predicate in ["copy_able", "send_able"] {
        analyze(
            &format!(
                "import std::meta;
                generic Group(First,Tail:std::meta::Types) = std::meta::{predicate}(Tail);
                func<T:Group<i32>> verify(){{}}
                func main(){{verify<i32>();}}"
            ),
            false,
        );
    }
    for (args, ok) in [("", true), ("<i32,i32>", true), ("<i32,bool>", false)] {
        analyze(
            &format!(
                "import std::meta;
            generic Same(T,U) = T == U;
            generic AllSame(First,Tail:std::meta::Types) = all(Tail, Same<First>);
            generic Group(First,Tail:std::meta::Types) = AllSame(First,Tail);
            func<T:Group{args}> verify(){{}}
            func main(){{verify<i32>();}}"
            ),
            ok,
        );
    }
}
