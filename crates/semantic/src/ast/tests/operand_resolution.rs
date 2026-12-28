use super::*;
use crate::ast::ops::*;
use crate::ast::{
    SymbolTable,
    function::FuncSymbol,
    linear::{Callee, ExprResult, OperandSource, build},
    types::{CompileType, base_type::DataType},
};
use crate::diagnostic::error::{IllegalUseError, ResolveError};
use crate::parser::out::{Span, TempCallee, TempExpr, TempLiteralKind, TempPath};
use mlc_syntax::operators::Operator;

fn path(name: &str) -> TempExpr {
    TempExpr::Path(TempPath {
        segments: vec![name.into()],
    })
}

fn literal(kind: TempLiteralKind, text: &str) -> TempExpr {
    TempExpr::Literal {
        kind,
        text: text.into(),
    }
}

#[test]
fn ordinary_references_reject_null_literals() {
    valid(
        "resource Handle:$i32{null=null;deconstruct=release(self);} func release(p:$i32){} func main(){var h:res<Handle> = null;}",
    );
    for source in [
        "func main(){val p:$i32=null;}",
        "#[unsafe]# func main(){var p:$i32=null;}",
        "func read(p:$i32){}func main(){read(null);}",
        "func bad()->$i32{return null;}",
        "unit Cell{pub p:$i32;};func main(){val c=Cell{null};}",
        "func main(){val a:[$i32:1]=[null];}",
        "func main(){var n=0;var p=@n;p=null;}",
        "unit Cell{pub p:$i32;};func main(){var n=0;var c=Cell{@n};c.p=null;}",
    ] {
        assert_error(
            source,
            "null",
            CompileError::IllegalUse(IllegalUseError::TypeMismatched {
                expected: "$i32".into(),
                found: "null".into(),
            }),
        );
    }
}

#[test]
fn global_bindings_reject_mutability_and_direct_reference_types() {
    assert_error(
        "global var counter = 1;",
        "counter",
        CompileError::IllegalUse(IllegalUseError::MutableGlobal),
    );
    for (declaration, at) in [
        ("global val p = @n;", "@n"),
        ("global val p:$i32 = @n;", "$i32"),
        ("global val p:$mut i32 = todo();", "$mut i32"),
        ("global val p:$$i32 = todo();", "$$i32"),
    ] {
        let source = format!("global const n = 1; {declaration}");
        assert_error(
            &source,
            at,
            CompileError::IllegalUse(IllegalUseError::GlobalReference),
        );
    }
    valid(
        "unit View { pub ptr:$i32; }; global const n = 1; global val view = View{@n}; func main() {}",
    );
    valid(
        "global val fixed = 1; global const k = 2; func main() { val p = @fixed; var local = k; val q = @mut local; }",
    );
}

#[test]
fn global_initialization_rejects_transitive_reads_and_indirect_calls() {
    assert_error(
        "export global val state=1;",
        "state",
        CompileError::IllegalUse(IllegalUseError::ExportGlobalVal),
    );
    for expr in ["state", "@state"] {
        invalid_semantics(&format!("global val state=1; global val copy={expr};"));
    }
    let cycle = "func a()->i32{return b()+state;} func b()->i32{return a();}";
    invalid_semantics(&format!("global val state=1;global val x=b();{cycle}"));
    valid(&format!(
        "global val state=1;{cycle} export func read()->i32{{return b();}}"
    ));
    valid(
        "global val x=f(3);func f(n:i32)->i32{if(n==0){return 1;}return g(n-1);}func g(n:i32)->i32{return f(n);}",
    );
    invalid_semantics(
        "func f()->i32{return 1;}func invoke()->i32{val p=function_get(f);return function_call(p);}global val x=invoke();",
    );
    invalid_semantics(
        "global val state=1;func<T> f(v:T)->i32{return state;}global val x=f<i32>(1);",
    );
    invalid_semantics(
        "global val state=1;unit U{};impl U { pub func read($self)->i32{return state;} }func start()->i32{val u=U{};return u.read();}global val x=start();",
    );
    let resource = "resource Handle:i32{null=-1;deconstruct=release(self);}global val state=1;func release(n:i32)->i32{return state;}func start()->i32{var h:res<Handle> = 2;return 0;}";
    valid(resource);
    invalid_semantics(&format!("{resource}global val x=start();"));
}

#[test]
fn invalid_operands_keep_their_diagnostic_spans() {
    for (source, expression, error) in [
        (
            "func main(){[];}",
            "[]",
            CompileError::Resolve(ResolveError::MissingType),
        ),
        (
            "func main(){$1;}",
            "$1",
            CompileError::IllegalUse(IllegalUseError::InvalidDereference),
        ),
        (
            "func main(){missing<i32>();}",
            "missing<i32>()",
            CompileError::Resolve(ResolveError::UnknownFunction),
        ),
        (
            "func main(){[7][true];}",
            "[7][true]",
            CompileError::IllegalUse(IllegalUseError::InvalidIndexAccess),
        ),
    ] {
        assert_error(source, expression, error);
    }
}

#[test]
fn a_poisoned_operand_does_not_cascade_and_null_is_a_literal() {
    let mut config = valid("func main(){}").config;
    let mut symbols = SymbolTable::new();
    let span: Span = (2..9).into();
    let nested = TempExpr::Unary {
        op: Operator::MutOf,
        value: Box::new((
            TempExpr::Unary {
                op: Operator::Dereference,
                value: Box::new((path("missing"), span)),
            },
            span,
        )),
    };
    let error = build::evaluate(&mut config, (nested, span), &mut symbols, None).unwrap_err();
    assert_eq!(error.span, span);
    let later = (16..21).into();
    let error =
        build::evaluate(&mut config, (path("other"), later), &mut symbols, None).unwrap_err();
    assert_eq!(error.span, later);
    assert_eq!(config.error_handle().errors.len(), 1);
    assert!(config.error_handle().errors.contains(&ErrorInfo::new(
        CompileError::Resolve(ResolveError::UnknownVariable),
        span
    )));

    let mut config = valid("func main(){}").config;
    let input = build::evaluate(
        &mut config,
        (literal(TempLiteralKind::Null, "null"), span),
        &mut symbols,
        None,
    )
    .unwrap();
    assert!(matches!(input.source, OperandSource::Result {
        value: ExprResult::Const { literal, .. }, ..
    } if literal.ty.is_empty() && literal.value == "null"));
    assert!(!config.is_poisoned());
}

#[test]
fn direct_and_explicit_generic_calls_record_concrete_types() {
    let ast = valid(
        "func direct(x:i32)->i32{return x;}func<T> identity(x:T)->T{return x;}func main(){var a=direct(7);var b=identity<i32>(7);}",
    );
    let i32_type = ast.symbols.get_base(DataType::Integer, 32, true);
    assert!(
        ast.symbols
            .generics
            .functions
            .get_by_name(&"identity".into())
            .is_some()
    );
    for (statement, expected_name) in main_body(&ast).iter().zip(["direct", "identity"]) {
        let OperandSource::Call {
            callee: Callee::Function(index),
            values,
            result_type,
            ..
        } = initializer(statement)
        else {
            panic!("expected direct ELIR call");
        };
        assert!(
            ast.symbols
                .functions
                .get(*index)
                .name
                .starts_with(expected_name)
        );
        assert_eq!(*result_type, Some(i32_type));
        assert_eq!(values[0].target, Some(i32_type));
        assert!(matches!(&values[0].source, OperandSource::Result {
            value: ExprResult::Const { literal, .. }, ..
        } if literal.value == "7"));
    }
}

#[test]
fn ordinary_call_never_falls_back_to_the_same_named_generic() {
    // Declaration checking ordinarily prevents the two entries from coexisting.
    for (kind, value, accepted) in [
        (TempLiteralKind::Integer, "1", true),
        (TempLiteralKind::Boolean, "true", false),
    ] {
        let mut config = valid("func main(){}").config;
        let mut symbols = SymbolTable::new();
        let span = (0..8).into();
        let ty = symbols.get_base(DataType::Integer, 32, true);
        let symbol = FuncSymbol {
            environment: 0,
            contract: Default::default(),
            parameter_bindings: Vec::new(),
            const_generics: vec![],
            macro_reads: Default::default(),
            const_instance: None,
            const_signature: None,
            constant: false,
            span,
            name: "choose".into(),
            params: vec![(ty, "x".into())],
            ret_type: Some(ty),
            generics: vec![],
            generic_map: Default::default(),
            attributes: Default::default(),
            exported: false,
        };
        let ordinary = symbols.functions.insert("choose".into(), symbol.clone());
        let mut generic = symbol;
        generic.generics.push("T".into());
        symbols.generics.functions.insert("choose".into(), generic);
        let expression = TempExpr::Call {
            callee: TempCallee::Expr(Box::new((path("choose"), span))),
            args: vec![(literal(kind, value), span)],
        };
        let resolved = build::evaluate(&mut config, (expression, span), &mut symbols, None);
        if accepted {
            assert!(matches!(resolved.unwrap().source, OperandSource::Call {
                callee: Callee::Function(index), ..
            } if index == ordinary));
            assert!(!config.is_poisoned());
        } else {
            assert!(resolved.is_err());
            assert!(config.is_poisoned());
        }
        assert!(symbols.instances.functions.is_empty());
    }
}

#[test]
fn method_call_prepends_a_typed_receiver() {
    let ast = valid(
        "unit Point{};impl Point { pub func get($self,index:i32)->i32{return index;} }func main(){var point=Point{};var value=point.get(0);}",
    );
    let OperandSource::Call {
        callee: Callee::Interface(index),
        result_type,
        values,
        ..
    } = initializer(&main_body(&ast)[1])
    else {
        panic!("expected method ELIR call");
    };
    let method = ast.symbols.interfaces.get(*index);
    assert_eq!(*result_type, method.ret_type);
    assert_eq!(values.len(), 2);
    assert_eq!(values[0].target, method.receiver_type());
    assert!(matches!(
        values[0].source,
        OperandSource::Unary {
            op: Operator::AddressOf,
            ..
        }
    ));
}

#[test]
fn index_operands_keep_element_types_and_pointee_mutability() {
    let ast = valid(
        "func main(){var list=[7,8];val shared=@list[0];val exclusive=@mut list[0];var a=shared[0];var b=exclusive[0];var c=list[0];var d=[7,8][0];exclusive[0]=9;}",
    );
    for (statement, (through_ref, writable)) in main_body(&ast)[3..7].iter().zip([
        (true, false),
        (true, true),
        (false, true),
        (false, false),
    ]) {
        let OperandSource::Index {
            element_type,
            through_ref: indirect,
            writable: place,
            ..
        } = initializer(statement)
        else {
            panic!("expected ELIR index");
        };
        assert!(
            matches!(ast.symbols.types.get(*element_type).unqualified(&ast.symbols.types),
            CompileType::Base(base) if base.data_type() == DataType::Integer && base.bits() == 32 && base.signed())
        );
        assert_eq!((*indirect, *place), (through_ref, writable));
        if through_ref {
            assert_eq!(element_type.is_immutable(&ast.symbols.types), !writable);
        }
    }
}

#[test]
fn reference_operations_keep_referent_qualification() {
    let ast = valid(
        "func main(){var value=1;var shared:$i32=@value;val exclusive:$mut i32=@mut value;$exclusive=2;val fixed=3;var read=@fixed;}",
    );
    let body = main_body(&ast);
    let OperandSource::Unary {
        op: Operator::AddressOf,
        ty: shared,
        ..
    } = initializer(&body[1])
    else {
        panic!("expected immutable borrow");
    };
    let OperandSource::Unary {
        op: Operator::MutOf,
        ty: exclusive,
        ..
    } = initializer(&body[2])
    else {
        panic!("expected mutable borrow");
    };
    assert_ne!(shared, exclusive);
    assert!(
        matches!(ast.symbols.types.get(*shared).unqualified(&ast.symbols.types), CompileType::Ref(reference) if !reference.mut_base)
    );
    assert!(
        matches!(ast.symbols.types.get(*exclusive).unqualified(&ast.symbols.types), CompileType::Ref(reference) if reference.mut_base)
    );
    assert_error(
        "func main(){val fixed=1;var write=@mut fixed;}",
        "@mut fixed",
        CompileError::IllegalUse(IllegalUseError::InvalidAssignment),
    );
}

#[test]
fn private_members_are_accessible_through_self_only() {
    for member in ["field", "method()"] {
        for public in ["", "pub "] {
            for receiver in ["self", "other"] {
                for (operator, indirect) in [(".", false), ("->", true)] {
                    let source = format!(
                        "unit Owner{{{public}field:i32;}};impl Owner {{ {public}func method($self)->i32{{return 1;}} pub func verify($self,other:Owner)->i32{{return {receiver}{operator}{member};}} }}func main(){{}}",
                    );
                    let accepted = if receiver == "self" {
                        indirect
                    } else {
                        !indirect && public == "pub "
                    };
                    if accepted {
                        valid(&source);
                    } else {
                        invalid_semantics(&source);
                    }
                }
            }
        }
    }
}
