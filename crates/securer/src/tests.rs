use super::*;
use mlc_diagnostic::{error::ErrorHandle, warning::WarningHandle};
use mlc_semantic::ast::{
    AbstractSyntaxTree, Function, TypeIndex,
    config::{FileId, GlobalConfig},
    symbols::PackageSymbolTable,
};

fn analyze(source: &str) -> Result<LinearBody, SafetyError> {
    let tokens = mlc_syntax::lexer::tokenize(source).unwrap();
    let (module, errors) = mlc_syntax::parser::parse(&tokens.tokens, source.len());
    assert!(errors.is_empty(), "{errors:?}");
    let config = GlobalConfig::for_file(
        FileId::from_target(0),
        vec![],
        String::new(),
        "test.mml".into(),
        ErrorHandle::new("test.mml".into()),
        WarningHandle::new("test.mml".into()),
    );
    let mut ast = AbstractSyntaxTree::new(config, module.unwrap(), Default::default());
    let mut symbols = PackageSymbolTable::new();
    if source.contains("import std::mem;") {
        let builtin = mlc_semantic::ast::builtins::BuiltinModule::Mem;
        let mut config = GlobalConfig::for_file(
            FileId::from_target(1),
            vec![],
            builtin.name().into(),
            builtin.name().into(),
            ErrorHandle::new(builtin.name().into()),
            WarningHandle::new(builtin.name().into()),
        );
        config.set_builtin_module(Some(builtin));
        AbstractSyntaxTree::new(config, builtin.declarations(), Default::default())
            .export(&mut symbols);
        symbols.set_imports(FileId::from_target(0), [FileId::from_target(1)]);
    }
    ast.analysis(&mut symbols);
    assert!(!ast.config.is_poisoned(), "{:?}", ast.config.error_handle());
    let (function, _) = ast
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
    let body = function.elir.as_ref().unwrap().as_ref().clone();
    check(&body, &symbols)?;
    Ok(body)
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
        let error = analyze(&source).unwrap_err();
        assert_eq!(error.kind, SafetyErrorKind::UseAfterMove);
    }
}

#[test]
fn moving_a_field_preserves_its_siblings_and_reassignment_restores_it() {
    let source = "unit Pair { pub first:res $mut i32; pub second:res $mut i32; }
        func consume(p:res $mut i32) {}
        func main(p:Pair, replacement:res $mut i32) -> i32 {
            var q:res = p;
            consume(q.first);
            val original = q.second[0];
            q.first = replacement;
            return original + q.first[0];
        }";
    assert!(analyze(source).is_ok());
    let source = source.replace("q.first = replacement;", "");
    assert_eq!(
        analyze(&source).unwrap_err().kind,
        SafetyErrorKind::UseAfterMove
    );
}

#[test]
fn lifetime_check_rejects_local_storage_including_owned_allocations() {
    let source = "func main() -> $i32 { var local = 0; return @local; }";
    assert_eq!(
        analyze(source).unwrap_err().kind,
        SafetyErrorKind::ReferenceReturnWithoutSource
    );
    let source = "func main(p:$i32) -> $i32 { return p; }";
    assert!(analyze(source).is_ok());
    let source = "import std::mem; #[unsafe]# func main() -> $i32 {
        var p:res = std::mem::alloc<i32>(1);
        return @p[0];
    }";
    assert_eq!(
        analyze(source).unwrap_err().kind,
        SafetyErrorKind::ReferenceReturnWithoutSource
    );
}

#[test]
fn reference_returns_follow_the_returned_value() {
    for source in [
        "global val n:i32=1; func main()->$i32 { return @n; }",
        "import std::mem; #[unsafe]# func main()->$mut i32 { return std::mem::address<i32>(8); }",
        "func make(p:res $mut i32)->res $mut i32{return p;} func main(p:res $mut i32)->res $mut i32{var q:res=make(p);return q;}",
        "unit Pair{pub p:res $mut i32;pub q:$i32;} func main(p:res $mut i32,q:$i32)->$i32{return Pair{p,q}.q;}",
    ] {
        assert!(analyze(source).is_ok(), "{source}");
    }
    for source in [
        "func identity(p:$i32)->$i32{return p;} func main()->$i32{var a=1;return identity(@a);}",
        "func main(p:$i32, flag:bool)->$i32{var a=1;var q=p;if(flag){q=@a;}return q;}",
        "func main(p:res $mut i32)->$i32{return @p[0];}",
        "unit Plain{pub n:i32;} func main()->$i32{return @Plain{1}.n;}",
        "unit Plain{pub n:i32;} func make()->Plain{return Plain{1};} func main()->$i32{return @make().n;}",
        "func main()->$i32{return @[1,2][0];}",
        "func make(p:res $mut i32)->res $mut i32{return p;} func main(p:res $mut i32)->$i32{return @make(p)[0];}",
        "unit Pair{pub p:res $mut i32;pub q:$i32;} func main(p:res $mut i32,q:$i32)->$i32{return @Pair{p,q}.p[0];}",
    ] {
        assert_eq!(
            analyze(source).unwrap_err().kind,
            SafetyErrorKind::ReferenceReturnWithoutSource,
            "{source}"
        );
    }
    let expired = "func make(p:res $mut i32)->res $mut i32{return p;}
        func main(p:res $mut i32)->i32{val q=@make(p)[0];return $q;}";
    assert_eq!(
        analyze(expired).unwrap_err().kind,
        SafetyErrorKind::ExpiredBorrow
    );
}

#[test]
fn global_initializers_cannot_move_from_global_storage() {
    use mlc_semantic::ast::linear::{
        ExprResult, OperandInput, OperandSource, Transfer, VariableId,
    };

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
        initializers
            .body
            .statements_mut()
            .push(mlc_semantic::ast::linear::Stmt::Assign {
                left: target,
                right: source,
                target_type: ty,
            });
    }
    assert_eq!(
        check_globals(&initializers, &mlc_semantic::ast::SymbolTable::new())
            .unwrap_err()
            .kind,
        SafetyErrorKind::MoveGlobal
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
    assert!(analyze(source).is_ok());
    assert!(analyze(&source.replace("i = i + 1;", "i += 1;")).is_ok());
    for invalid in [
        source.replace("i = i + 1;", "i += 0;"),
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
            analyze(&invalid).unwrap_err().kind,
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
    }
    func main(buffer:$mut Buffer, replacement:res $mut res $mut i32) {
        var next:res = replacement;
        var i:u64 = 0;
        while (i < buffer -> length) {
            next[i] = buffer -> data[i];
            i = i + 1;
        }
        buffer -> data = next;
    }";
    assert!(analyze(source).is_ok());
}

#[test]
fn borrow_liveness() {
    use SafetyErrorKind::*;
    let run = |body: &str| {
        analyze(&format!(
            "func main(flag:bool) -> i32 {{ var a=1; var b=2; {body} }}"
        ))
        .map(drop)
        .map_err(|e| e.kind)
    };
    assert_eq!(run("val p=@a; a=2; return $p;"), Err(BorrowConflict));
    assert_eq!(run("val p=@a; val x=$p; a=2; return x;"), Ok(()));
    assert_eq!(
        run("val p=@mut a; val q=@$p; $p=2; return $q;"),
        Err(BorrowConflict)
    );
    assert_eq!(
        run("val p=@mut a; val q=@$p; val x=$q; $p=2; return x;"),
        Ok(())
    );
    assert_eq!(run("var p=@a; if(flag){p=@b; a=3;} return $p;"), Ok(()));
    assert_eq!(
        run("var p=@a; if(flag){p=@b;} a=3; return $p;"),
        Err(BorrowConflict)
    );
    assert_eq!(
        run("val p=@a; while(flag){b=$p; a=2; continue;} return b;"),
        Err(BorrowConflict)
    );
    assert_eq!(
        run("val p=@a; while(flag){b=$p; a=2; break;} return b;"),
        Ok(())
    );
    assert_eq!(
        run("var p=@a; if(flag){var c=3; p=@c;} return $p;"),
        Err(ExpiredBorrow)
    );
}

#[test]
fn branch_demand_tracks_the_holder_of_each_copy() {
    use SafetyErrorKind::BorrowConflict;
    let run = |body: &str| {
        analyze(&format!(
            "unit Pair{{pub x:$i32;pub y:$i32;}}
             func identity(v:$i32)->$i32{{return v;}}
             func main(flag:bool,i:i32)->i32{{var a=1;var b=2;var p=@a;var q=p;{body}}}"
        ))
        .map(drop)
        .map_err(|e| e.kind)
    };
    for body in [
        "if(flag){p=@b;a=3;}return $p;",
        "val x=$q;if(flag){p=@b;a=3;}return $p+x;",
        "if(flag){q=@b;a=3;}return $q;",
        "if(flag){p=@b;a=3;}val r=p;p=@b;return $r;",
        "if(flag){p=@b;a=3;}p=p;return $p;",
        "if(flag){p=@b;a=3;}return $identity(p);",
        "var t=Pair{p,q};if(flag){t.x=@b;a=3;}return $t.x;",
        "var t=[p,q];if(flag){t[0]=@b;a=3;}return $t[0];",
        "while(flag){p=@b;a=3;break;}return $p;",
        "if(flag){if(i==1){p=@b;a=3;}}return $p;",
    ] {
        assert_eq!(run(body), Ok(()), "{body}");
    }
    for body in [
        "if(flag){p=@b;a=3;}return $p+$q;",
        "if(flag){p=@b;a=3;}p=q;return $p;",
        "if(flag){p=@b;a=3;}return $identity(q);",
        "var t=Pair{p,q};if(flag){t.x=@b;a=3;}return $t.y;",
        "var t=[p,q];if(flag){t[i]=@b;a=3;}return $t[0];",
        "while(flag){b=$q;p=@b;a=3;continue;}return 0;",
    ] {
        assert_eq!(run(body), Err(BorrowConflict), "{body}");
    }
}

#[test]
fn loop_borrows_distinguish_current_and_earlier_iterations() {
    let run = |body: &str| {
        analyze(&format!(
            "func main()->i32{{var a=1;var b=2;var i=0;var x=0;var p=@mut b;{body}return x+$p;}}"
        ))
        .map(drop)
        .map_err(|e| e.kind)
    };
    for body in [
        "while(i<2){x=$p;p=@mut a;i=i+1;}",
        "while(i<2){val n=@mut a;$n=3;x=$p;p=n;break;}",
        "while(i<2){$p=7;x=$p;p=@mut a;i=i+1;}",
        "while(i<2){x=$p;while(i<2){p=@mut a;break;}i=i+1;}",
        "while(i<2){val n=@$p;x=$n;p=@mut a;i=i+1;}",
        "while(i<2){while(i<2){x=$p;p=@mut a;i=i+1;}break;}",
    ] {
        assert_eq!(run(body), Ok(()), "{body}");
    }
    for body in [
        "while(i<2){val n=@mut a;x=$p;p=n;i=i+1;}",
        "while(i<2){val n=@mut a;$n=3;x=$p;p=n;i=i+1;}",
        "while(i<2){val n=@mut a;$n=3;x=$p;p=n;i=i+1;continue;}",
        "while(i<2){while(i<2){val n=@mut a;x=$p;p=n;break;}i=i+1;}",
        "while(i<2){while(i<2){val n=@mut a;x=$p;p=n;i=i+1;}break;}",
        "while(i<2){p=@mut a;a=3;i=i+1;}",
    ] {
        assert_eq!(run(body), Err(SafetyErrorKind::BorrowConflict), "{body}");
    }
}

#[test]
fn projected_loans_and_parameter_aliases() {
    use SafetyErrorKind::*;
    let run = |src: &str| analyze(src).map(drop).map_err(|e| e.kind);
    let pair = "unit Pair {pub a:i32; pub b:i32;}
 func main()->i32 {var t=Pair{1,2}; val p=@t.a; t.b=5; return $p;}";
    assert_eq!(run(pair), Ok(()));
    assert_eq!(run(&pair.replace("t.b=5", "t.a=5")), Err(BorrowConflict));
    assert_eq!(
        run("func main(p:$mut i32)->i32 {val q=p; val x=@$q; $p=2; return $x;}"),
        Err(BorrowConflict)
    );
    assert_eq!(
        run("func main(p:$i32)->$i32 {var x=1; return @x;}"),
        Err(ReferenceReturnWithoutSource)
    );
    assert_eq!(
        run("func main(p:$i32)->$i32 {val q=p; return @$q;}"),
        Ok(())
    );
    assert_eq!(
        run(
            "func take(p:res $mut i32){} func main(p:res $mut i32)->i32 {val q=@p[0]; take(p); return $q;}"
        ),
        Err(BorrowConflict)
    );
    let array = "func main(i:i32)->i32 {var a:[i32:2]=[1,2]; val p=@a[0]; a[1]=3; return $p;}";
    assert_eq!(run(array), Ok(()));
    assert_eq!(run(&array.replace("a[1]", "a[i]")), Err(BorrowConflict));
}

#[test]
fn moving_an_owner_keeps_the_sources_of_its_distinct_fields() {
    let source = "unit Owner {pub data:res $mut i32;pub first:$i32;pub second:$i32;}
        func main(data:res $mut i32)->i32 {
            var x=1;var y=2;
            var a:res=Owner{data,@x,@y};
            var b:res=a;
            val p=b.first;
            y=4;
            return $p;
        }";
    analyze(source).unwrap();
    assert_eq!(
        analyze(&source.replace("y=4", "x=4")).unwrap_err().kind,
        SafetyErrorKind::BorrowConflict
    );
}

#[test]
fn aggregate_provenance_tracks_nested_copies_updates_and_joins() {
    let run = |body: &str, write: &str| {
        let source = format!(
            "unit Pair{{pub a:$i32;pub b:$i32;}}
        unit Outer{{pub inner:Pair;}}
        func main(i:i32,c:bool)->i32{{var x=1;var y=2;var z=3;
        var pair=Pair{{@x,@y}}; {body} {write}=9;return $p;}}"
        );
        analyze(&source).map(drop).map_err(|e| e.kind)
    };
    for (body, live) in [
        ("val p=pair.a;", "x"),
        ("val t=Outer{pair};val u=t;val p=u.inner.b;", "y"),
        ("pair.a=@z;val p=pair.a;", "z"),
        ("pair=Pair{@y,@z};val p=pair.a;", "y"),
        ("if(c){pair.a=@z;}val p=pair.a;", "xz"),
        ("val items=[@x,@y];val p=items[1];", "y"),
        ("val items=[@x,@y];val p=items[i];", "xy"),
    ] {
        for write in ["x", "y", "z"] {
            let expected = if live.contains(write) {
                Err(SafetyErrorKind::BorrowConflict)
            } else {
                Ok(())
            };
            assert_eq!(run(body, write), expected, "{body} write {write}");
        }
    }
}

#[test]
fn references_across_calls() {
    use SafetyErrorKind::*;
    let run = |src: &str| analyze(src).map(drop).map_err(|e| e.kind);
    assert_eq!(
        run(
            "func identity(p:$i32)->$i32{return p;} func main()->i32{var a=1;val p=identity(@a);a=3;return $p;}"
        ),
        Err(BorrowConflict)
    );
    assert_eq!(
        run(
            "func update(p:$mut i32){$p=1;} func main(p:$mut i32)->i32{val q=@$p;update(p);return $q;}"
        ),
        Err(BorrowConflict)
    );
    assert_eq!(
        run("unit Out {pub value:$i32;} func main(out:$mut Out){var a=1;out->value=@a;}"),
        Err(EscapingStore)
    );
}

#[test]
fn borrowing_pointer_storage_excludes_direct_use_until_last_deref() {
    let source = "func main()->i32 {
        var a=10; var p=@mut a; var q=@mut p; var r=@mut q;
        $$q=20; return $$$r;
    }";
    assert_eq!(
        analyze(source).unwrap_err().kind,
        SafetyErrorKind::BorrowConflict
    );
}

#[test]
fn lifetime_and_borrow_checks_are_mandatory() {
    let expired =
        "func main(flag:bool)->i32 {var a=0; var p=@a; if(flag){var b=1; p=@b;} return $p;}";
    let conflict = "func main()->i32 {var a=0; val p=@a; a=1; return $p;}";
    assert_eq!(
        analyze(expired).unwrap_err().kind,
        SafetyErrorKind::ExpiredBorrow
    );
    assert_eq!(
        analyze(conflict).unwrap_err().kind,
        SafetyErrorKind::BorrowConflict
    );
}

#[test]
fn call_reservations_allow_reads_but_not_aliasing_or_nested_writes() {
    let run = |body: &str| {
        analyze(&format!(
            r#"
            func store(dst:$mut i32, value:i32) {{ $dst=value; }}
            func modify(dst:$mut i32)->i32 {{ $dst=3; return 4; }}
            func also_read(dst:$mut i32, src:$i32) {{ $dst=$src; }}
            func main()->i32 {{var a=1; {body} return a;}}
        "#
        ))
        .map(drop)
        .map_err(|e| e.kind)
    };
    assert_eq!(run("store(@mut a,a+1);"), Ok(()));
    for body in [
        "store(@mut a,modify(@mut a));",
        "also_read(@mut a,@a);",
        "val p=@mut a; store(p,a);",
        "val p=@a; store(@mut a,2); val copy=$p;",
    ] {
        assert_eq!(run(body), Err(SafetyErrorKind::BorrowConflict), "{body}");
    }
}

#[test]
fn simultaneous_arguments_need_independent_permissions() {
    let run = |params: &str, body: &str| {
        analyze(&format!(
            "unit Pair{{pub a:i32;pub b:i32;}}
             func both(d:$mut i32,e:$mut i32){{$d=$e;}}
             func shared(d:$i32,e:$i32){{val x=$d+$e;}}
             func main({params}){{{body}}}"
        ))
        .map(drop)
        .map_err(|e| e.kind)
    };
    let conflict = Err(SafetyErrorKind::BorrowConflict);
    assert_eq!(run("p:$mut i32", "both(p,p);"), conflict);
    assert_eq!(run("p:$i32", "shared(p,p);"), Ok(()));
    for body in [
        "var a=1;val p=@mut a;both(p,p);",
        "var a=1;val p=@mut a;val q=p;both(p,q);",
        "var a=1;val p=@mut a;both(@mut $p,@mut $p);",
        "var a=1;var b=2;var p=@mut a;if(flag){p=@mut b;}both(p,@mut a);",
    ] {
        assert_eq!(run("flag:bool", body), conflict, "{body}");
    }
    assert_eq!(run("", "var t=Pair{1,2};both(@mut t.a,@mut t.b);"), Ok(()));
}

#[test]
fn conditional_reborrow_paths_are_alternatives() {
    let run = |body: &str| {
        analyze(&format!(
            "func put(p:$mut i32){{$p=1;}}
             func main(flag:bool)->i32{{var a=1;var p=@mut a;{body}}}"
        ))
        .map(drop)
        .map_err(|e| e.kind)
    };
    for body in [
        "if(flag){p=@mut $p;}return $p;",
        "if(flag){p=@mut $p;}val q=@mut $p;$q=1;return $p;",
        "if(flag){val q=@mut $p;p=q;}return $p;",
        "if(flag){p=@mut $p;}$p=3;return a;",
        "if(flag){p=@mut $p;}$p=$p+1;return $p;",
        "if(flag){p=@mut $p;}put(p);put(p);return $p;",
    ] {
        assert_eq!(run(body), Ok(()), "{body}");
    }
    for body in [
        "if(flag){p=@mut $p;}val q=@mut $p;$p=3;return $q;",
        "if(flag){p=@mut $p;}val q=@$p;put(p);return $q;",
    ] {
        assert_eq!(run(body), Err(SafetyErrorKind::BorrowConflict), "{body}");
    }
}

#[test]
fn if_variant_consumes_owned_union_even_on_the_fallback_path() {
    let run = |body: &str| {
        analyze(&format!(
            "unit Owner {{pub p:res $mut i32;}}
             union U = Owner | i32;
             func consume(value:U) {{}}
             func main(value:U) {{ {body} }}"
        ))
        .map(drop)
        .map_err(|e| e.kind)
    };
    for body in [
        "if val n:i32=value {} else {consume(value);}",
        "if var n:i32=value {} consume(value);",
    ] {
        assert_eq!(run(body), Err(SafetyErrorKind::UseAfterMove), "{body}");
    }
    assert_eq!(run("if val n:i32=@value {} consume(value);"), Ok(()));
}

#[test]
fn nested_variant_reads_preserve_outer_loans_for_later_arms() {
    let run = |write: &str| {
        analyze(&format!(
            "union U = i32 | bool;
             func main()->i32{{
                var outer:U=1;
                var inner:U=2;
                match(x=@outer){{
                    i32=>{{ if val y:i32=@inner {{return $x+$y;}} }},
                    bool=>{{ {write} if($x){{return 1;}} }}
                }}
                return 0;
             }}"
        ))
        .map(drop)
        .map_err(|e| e.kind)
    };
    assert_eq!(run("inner=3;"), Ok(()));
    assert_eq!(run("outer=3;"), Err(SafetyErrorKind::BorrowConflict));
}

#[test]
fn scope_exit_expires_only_borrows_of_departing_locals() {
    let run = |body: &str| {
        analyze(&format!(
            "union U = i32 | bool;
             func main(flag:bool)->i32{{var a=1;var p=@a;{body}return $p;}}"
        ))
        .map(drop)
        .map_err(|e| e.kind)
    };
    for body in [
        "anonymous {var b=2;p=@b;}",
        "while(flag){var b=2;p=@b;break;}",
        "while(flag){var b=2;p=@b;continue;}",
        "var u:U=1; if var x:i32=u {p=@x;}",
    ] {
        assert_eq!(run(body), Err(SafetyErrorKind::ExpiredBorrow), "{body}");
    }
    assert_eq!(
        run("anonymous {var b=2;anonymous {p=@b;}val n=$p;p=@a;}"),
        Ok(())
    );
}

#[test]
fn sibling_scopes_and_three_exits() {
    let src = "func main(flag:bool,i:i32)->i32{
        var a=1;var p=@a;
        while(flag){
            anonymous {
                match(i){
                    0 => {var x=2;p=@x;break;},
                    1 => {var y=3;p=@y;continue;},
                    _ => {p=@a;}
                }
            }
        }
        return $p;
    }";
    assert_eq!(
        analyze(src).unwrap_err().kind,
        SafetyErrorKind::ExpiredBorrow
    );
    analyze(&src.replace("p=@x;", "p=@a;").replace("p=@y;", "p=@a;")).unwrap();
}

#[test]
fn non_exiting_loop_restores_sibling_context() {
    analyze(
        "func main(flag:bool)->i32{
        var a=1;val p=@a;
        if(flag){while(true){if(false){break;}continue;}}
        else{anonymous {val q=p;return $q;}}
        return $p;
    }",
    )
    .unwrap();
}

#[test]
fn resource_cleanup_preserves_distinct_loop_exits() {
    let src = "func main(data:res $mut i32,flag:bool,i:i32)->i32{
        var owner:res=data;var x=0;var p=@x;
        while(flag){
            var q:res=owner;
            if(i==0){p=@q[0];break;}
            if(i==1){owner=q;continue;}
            if(i==2){break;}
            return q[0];
        }
        return $p;
    }";
    assert_eq!(
        analyze(src).unwrap_err().kind,
        SafetyErrorKind::ExpiredBorrow
    );
    analyze(&src.replace("p=@q[0];", "val y=q[0];")).unwrap();
}

#[test]
fn external_stores_cannot_change_borrow_sources() {
    let check = |body: &str| {
        analyze(&format!(
            "unit Out{{pub value:$i32;pub n:i32;}}
             func main(out:$mut Out,v:$i32,other:Out){{{body}}}"
        ))
        .map(drop)
        .map_err(|error| error.kind)
    };
    for body in [
        "out->value=v;",
        "val alias=out;alias->value=v;",
        "$out=Out{v,0};",
        "$out=other;",
        "out->value=other.value;",
    ] {
        assert_eq!(check(body), Err(SafetyErrorKind::EscapingStore), "{body}");
    }
    for source in [
        "func main(out:$mut str,v:str){$out=v;}",
        "func main(out:$mut [$i32:2],v:[$i32:2]){$out=v;}",
        "union U = $i32 | bool; func main(out:$mut U,v:U){$out=v;}",
        "unit A{pub x:$i32;}unit B{pub a:A;}func main(out:$mut B,v:B){$out=v;}",
    ] {
        assert_eq!(
            analyze(source).unwrap_err().kind,
            SafetyErrorKind::EscapingStore,
            "{source}"
        );
    }
    assert_eq!(check("out->n=$v;"), Ok(()));
    assert_eq!(check("var local=other;local.value=v;"), Ok(()));
}

#[test]
fn only_common_reborrow_ancestors_authorize_writes() {
    let run = |body: &str| {
        analyze(&format!(
            "func main(flag:bool)->i32{{
                var a=1;var i=0;var x=0;var p=@mut a;val q=@mut $p;
                {body}
            }}"
        ))
        .map(drop)
        .map_err(|e| e.kind)
    };
    for body in [
        "if(flag){p=@mut $q;}val n=@mut $p;$n=3;return $q;",
        "while(i<1){val n=@mut $p;$n=3;x=$q;p=@mut $q;i=i+1;}return x;",
        "if(flag){p=@mut $q;}val n=@mut $p;val m=@mut $n;$m=3;return $q;",
    ] {
        assert_eq!(run(body), Err(SafetyErrorKind::BorrowConflict), "{body}");
    }
    for body in [
        "if(flag){p=@mut $q;}else{p=@mut $q;}val n=@mut $p;$n=3;return $q;",
        "p=@mut $q;while(i<1){val n=@mut $p;$n=3;x=$q;p=@mut $q;i=i+1;}return x;",
    ] {
        assert_eq!(run(body), Ok(()), "{body}");
    }
}

#[test]
fn parameter_write_contracts_check_sources_and_callers() {
    let run = |body: &str| {
        analyze(&format!(
            "unit Out{{pub value:$i32;}}
        func put(out:$mut Out*,v:$i32'){{out->value=v;}}
        {body}"
        ))
        .map(drop)
        .map_err(|e| e.kind)
    };
    use SafetyErrorKind::*;
    for body in [
        "func main(o:$mut Out*,v:$i32',bad:$i32){o->value=bad;}",
        "func main(o:$mut Out*,v:$i32'){var b=1;o->value=@b;}",
        "func main(o:$mut Out*,v:$i32',bad:$i32){put(o,bad);}",
        "func main(o:$mut Out,v:$i32){put(o,v);}",
    ] {
        assert_eq!(run(body), Err(EscapingStore), "{body}");
    }
    assert_eq!(run("func main(o:$mut Out*,v:$i32'){put(o,v);}"), Ok(()));
    assert_eq!(
        run(
            "func main()->i32{var a=1;var o=Out{@a};anonymous{var b=2;put(@mut o,@b);}return $o.value;}"
        ),
        Err(ExpiredBorrow)
    );
    assert_eq!(
        run("func main()->i32{var a=1;var b=2;var o=Out{@a};put(@mut o,@b);b=3;return $o.value;}"),
        Err(BorrowConflict)
    );
    assert_eq!(
        run("func main()->i32{var a=1;var b=2;var o=Out{@a};put(@mut o,@b);return $o.value;}"),
        Ok(())
    );
}

#[test]
fn stored_receiver_contract_distinguishes_the_owner() {
    for receiver in ["$'self", "$mut 'self"] {
        let source = format!("unit Holder{{pub data:$i32;}}
            impl Holder {{
                pub func get({receiver})->'$i32{{return self->data;}}
            }}
            func main()->i32{{var a=1;var p=@a;anonymous{{var h=Holder{{@a}};p=h.get();}}return $p;}}");
        analyze(&source).unwrap();
        assert_eq!(
            analyze(&source.replace("var h=Holder{@a}", "var b=2;var h=Holder{@b}"))
                .unwrap_err()
                .kind,
            SafetyErrorKind::ExpiredBorrow
        );
    }
}

#[test]
fn indirect_writes_retain_sources() {
    let source = "unit Out{pub value:$i32;}
        func put(out:$mut Out*,v:$i32'){out->value=v;}
        func main()->i32{var a=1;var o=Out{@a};
            val f:func($mut Out*,$i32')=function_get(put);
            anonymous{var b=2;function_call(f,@mut o,@b);}return $o.value;}";
    assert_eq!(
        analyze(source).unwrap_err().kind,
        SafetyErrorKind::ExpiredBorrow
    );
}

#[test]
fn nested_loop_replay_preserves_outer_demand_and_strong_updates() {
    let source = "func main(flag:bool, again:bool)->i32 {
        var a=1;
        var b=2;
        var c=3;
        var p=@a;
        var q=@a;
        while(flag) {
            while(again) { q=p; }
            p=@b;
        }
        b=4;
        return $q;
    }";
    // Only a later outer iteration can carry @b through the inner loop.
    assert_eq!(
        analyze(source).unwrap_err().kind,
        SafetyErrorKind::BorrowConflict
    );
    assert!(analyze(&source.replace("b=4;", "q=@c; b=4;")).is_ok());
    assert!(analyze(&source.replace("b=4;", "c=4;")).is_ok());
}

#[test]
fn nested_loop_local_escape_keeps_expiration_check() {
    let source = "func main(flag:bool)->i32 {
        var a=1;
        var p=@a;
        while(flag) {
            var b=2;
            while(flag) { p=@b; }
        }
        return $p;
    }";
    assert_eq!(
        analyze(source).unwrap_err().kind,
        SafetyErrorKind::ExpiredBorrow
    );
}

#[test]
fn nested_loop_copies_observe_the_value_at_the_copy_site() {
    let source = "func main(flag:bool, again:bool)->i32 {
        var a=0;
        var b=1;
        var c=2;
        var p=@a;
        var q=@a;
        while(flag) {
            while(again) {
                q=@b;
                p=q;
                q=@c;
            }
        }
        c=3;
        return $p;
    }";
    assert!(analyze(source).is_ok());
    let conflict = analyze(&source.replace("c=3;", "b=3;")).unwrap_err();
    assert_eq!(conflict.kind, SafetyErrorKind::BorrowConflict);
    assert_eq!(conflict.span.start, source.find("c=3;").unwrap());
}

#[test]
fn sibling_loops_share_outer_history_but_retire_inner_slots() {
    let source = "func main(flag:bool)->i32 {
        var a=0;
        var b=1;
        var p=@a;
        var q=@a;
        while(flag) {
            var local=1;
            var r=@local;
            while(flag) { r=p; q=@b; }
            while(flag) { p=q; }
        }
        b=3;
        return $p;
    }";
    assert_eq!(
        analyze(source).unwrap_err().kind,
        SafetyErrorKind::BorrowConflict
    );
    assert!(analyze(&source.replace("b=3;", "p=@a; b=3;")).is_ok());
}
