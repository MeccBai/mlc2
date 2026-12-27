use super::*;
use crate::parser::out::{CapabilityExpr as Cap, TempConstraints, TempGeneric};

fn generic(source: &str) -> TempGeneric {
    let TempGlobalStmt::Generic(declaration) = parse_ok(source).remove(0).0 else {
        panic!("expected a generic declaration")
    };
    declaration
}

#[test]
fn positive_expression_preserves_precedence_and_source_ranges() {
    let source = "export generic N(T) = Integer(T) || Float(T) && std::meta::min_bits(T, 32);";
    let def = generic(source);
    assert_eq!(def.parameters[0].name, "T");
    assert_eq!(def.visibility, Visibility::Export);
    assert!(def.requirements.is_empty());
    let encoded = serde_json::to_string(&def).unwrap();
    assert_eq!(serde_json::from_str::<TempGeneric>(&encoded).unwrap(), def);
    let Some((Cap::Or(first, last), span)) = def.expression else {
        panic!()
    };
    assert_eq!(
        &source[span.into_range()],
        "Integer(T) || Float(T) && std::meta::min_bits(T, 32)"
    );
    assert_eq!(&source[first.1.into_range()], "Integer(T)");
    let Cap::And(_, call) = last.0 else { panic!() };
    let Cap::Call(path, args) = call.0 else {
        panic!()
    };
    assert_eq!(path.segments, ["std", "meta", "min_bits"]);
    assert!(matches!(args[1].0, TempType::ConstArgument(_)));
    let grouped = generic("generic N(T) { return (A(T) || B(T)) && C(T); }");
    let Some((Cap::And(group, _), _)) = grouped.expression else {
        panic!()
    };
    assert!(matches!(group.0, Cap::Or(..)));
}

#[test]
fn interface_tracks_local_parameters_associated_types_and_method_metadata() {
    let def = generic(
        "generic Getter(T, U) = interface<R:Numeric> T {
        using Item;
        #[operator(Call)]#
        func call('$self, x:U, env flag:bool) -> 'R;
    } && T::Item == U;",
    );
    let Some((Cap::And(left, right), _)) = def.expression else {
        panic!()
    };
    let Cap::Interface {
        target,
        parameters,
        requirements,
    } = left.0
    else {
        panic!()
    };
    assert_eq!(target.0.dump(), "T");
    assert_eq!(parameters[0].dump(), "R: Numeric");
    assert!(matches!(&requirements[0].0, TempConstraints::Using(name) if name=="Item"));
    let TempConstraints::Interface(method) = &requirements[1].0 else {
        panic!()
    };
    assert_eq!(method.attributes, ["operator(Call)"]);
    assert_eq!(method.receiver_slot, Some((0, 0)));
    assert!(method.params[1].environment);
    let Cap::Equal(a, b) = right.0 else { panic!() };
    assert_eq!(a.0.dump(), "T::Item");
    assert_eq!(b.0.dump(), "U");
}

#[test]
fn interface_alias_keeps_full_type_and_rhs_span() {
    for rhs in [
        "T::Item",
        "std::meta::return_of<T>",
        "std::meta::Tuple<T, U>",
        "$mut U",
        "[U: 4]",
    ] {
        let source = format!(
            "generic Reader(T,U) = interface T {{ using R = {rhs}; func read($self)->R; }} && Numeric(R);"
        );
        let def = generic(&source);
        let encoded = serde_json::to_string(&def).unwrap();
        assert_eq!(serde_json::from_str::<TempGeneric>(&encoded).unwrap(), def);
        let Some((Cap::And(left, _), _)) = def.expression else {
            panic!()
        };
        let Cap::Interface { requirements, .. } = left.0 else {
            panic!()
        };
        let TempConstraints::Alias(name, (_, span)) = &requirements[0].0 else {
            panic!()
        };
        assert_eq!(name, "R");
        assert_eq!(&source[span.into_range()], rhs);
    }
}

#[test]
fn all_distinguishes_member_projection_and_explicit_pack() {
    for (input, members) in [
        ("std::meta::members_of<T>()", true),
        ("members_of<T>()", true),
        ("T", false),
    ] {
        let def = generic(&format!(
            "generic A(T) = all({input}, lib::Convertible<i32>);"
        ));
        let Some((
            Cap::All {
                source,
                members: actual,
                predicate,
            },
            _,
        )) = def.expression
        else {
            panic!()
        };
        assert_eq!(actual, members);
        assert_eq!(source.0.dump(), "T");
        assert!(matches!(predicate.0, TempType::Generic { .. }));
    }
}

#[test]
fn constraint_slots_are_independent_of_aggregate_slots() {
    let module = parse_ok("func<F:'1Callable<'1$i32, '2$i32>> verify(f:F) {}");
    let TempGlobalStmt::Func(f) = &module[0].0 else {
        panic!()
    };
    let param = &f.symbol.generics[0];
    assert_eq!(param.receiver_slot, Some(1));
    assert_eq!(param.constraint_args[0].0.slot_marks(), [(0, 1)]);
    assert_eq!(param.constraint_args[1].0.slot_marks(), [(0, 2)]);
}

#[test]
fn visiting_capabilities_keeps_scopes_and_all_predicate_paths() {
    use crate::parser::visit::{Visit, Visitor};
    #[derive(Default)]
    struct Paths {
        depth: usize,
        names: Vec<(usize, String)>,
    }
    impl Visitor for Paths {
        fn path(&mut self, path: &TempPath) {
            self.names.push((self.depth, path.segments.join("::")));
        }
        fn enter_generics(&mut self, _: &[GenericParam]) {
            self.depth += 1;
        }
        fn leave_generics(&mut self, _: &[GenericParam]) {
            self.depth -= 1;
        }
    }
    let def = generic(
        "generic A(T) = interface<R:lib::Numeric> T {using X = lib::Value; func get($self)->R;} && all(T, lib::Copy);",
    );
    let mut paths = Paths::default();
    def.visit(&mut paths);
    assert_eq!(paths.depth, 0);
    assert!(paths.names.contains(&(2, "lib::Numeric".into())));
    assert!(paths.names.contains(&(2, "lib::Value".into())));
    assert!(def.dump().contains("using X = lib::Value;"));
    assert!(paths.names.contains(&(1, "lib::Copy".into())));
    assert!(def.dump().contains("all(T, lib::Copy)"));
}

#[test]
fn rejects_negation_statements_and_malformed_predicates() {
    for source in [
        "generic A(T) = !Copy(T);",
        "generic A(T) = Copy(T) && !Send(T);",
        "generic A(T) = T != i32;",
        "generic A(T) = Copy(T) || ;",
        "generic A(T) = all(T);",
        "generic A(T) = all(T, Copy, Extra);",
        "generic A(T) = interface T { generic_is_copy; };",
        "generic A(T) = interface T { using R = ; };",
        "generic A(T) = interface T { using R = T::Item };",
        "generic A(T) { return Copy(T); return Send(T); }",
        "generic A(T) { var x = Copy(T); return x; }",
        "generic A() = Copy(T);",
        "func<F:Callable<Vec<'i32>>> bad(){}",
    ] {
        let lexed = tokenize(source).unwrap();
        assert!(!parse(&lexed.tokens, source.len()).1.is_empty(), "{source}");
    }
}

#[test]
fn capability_and_contract_words_are_reserved() {
    use crate::lexer::{TokenPack, token::Token};
    for keyword in [Token::Interface, Token::Pre, Token::Check] {
        let word = keyword.to_string();
        assert_eq!(
            tokenize(&word).unwrap().tokens[0].0,
            TokenPack::KeyWord(keyword)
        );
        let src = format!("func {word}() {{}}");
        let lexed = tokenize(&src).unwrap();
        assert!(!parse(&lexed.tokens, src.len()).1.is_empty());
        parse_ok(&format!("func {word}_value() {{}}"));
    }
}
