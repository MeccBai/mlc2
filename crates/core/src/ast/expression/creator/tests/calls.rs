use std::collections::HashMap;
use std::rc::Rc;

use crate::ast::{
    config::Config,
    expression::{Expression, FuncCall},
    function::{FuncSymbol, InterfaceSymbol},
    statement::Variable,
    types::CompileType,
    types::UnitType,
    types::base_type::DataType,
    {EnumBool, SymbolTable},
};
use crate::diagnostic::error::ErrorHandle;
use crate::diagnostic::warning::WarningHandle;
use crate::parser::out::{TempCallee, TempExpr, TempLiteralKind, TempPath};

fn setup() -> (Config, SymbolTable) {
    (
        Config::new(
            crate::ast::config::FileId::new(0),
            Vec::new(),
            "test".into(),
            "test".into(),
            ErrorHandle::new("test".into()),
            WarningHandle::new("test".into()),
        ),
        SymbolTable::new(),
    )
}

fn path(name: &str) -> TempExpr {
    TempExpr::Path(TempPath {
        segments: vec![name.into()],
    })
}

fn integer(value: &str) -> TempExpr {
    TempExpr::Literal {
        kind: TempLiteralKind::Integer,
        text: value.into(),
    }
}

#[test]
fn plain_function_call_resolves_symbol_arguments_and_return_type() {
    let (mut config, mut symbols) = setup();
    let span = (0..8).into();
    let i32_type = symbols.get_base(DataType::Integer, 32, true);
    let index = symbols.functions.insert(
        "identity".into(),
        FuncSymbol {
            constant: false,
            span: (0..0).into(),
            name: "identity".into(),
            params: vec![(i32_type, "value".into())],
            ret_type: Some(i32_type),
            generics: Vec::new(),
            generic_map: HashMap::new(),
            attributes: Default::default(),
            exported: false,
        },
    );
    let call = TempExpr::Call {
        callee: TempCallee::Expr(Box::new((path("identity"), span))),
        args: vec![(integer("7"), span)],
    };

    let expression = Expression::new(&mut config, (call, span), &mut symbols, None);
    assert!(matches!(
        &expression,
        Expression::FuncCallE(FuncCall {
            callee: None,
            func: EnumBool::False(actual),
            args,
            ..
        }, ..) if *actual == index && args.len() == 1
    ));
    assert_eq!(
        expression.type_inference(&mut config, &mut symbols),
        i32_type
    );
    assert!(config.error_handle().errors.is_empty());
}

#[test]
fn regular_function_wins_over_generic_candidate_without_argument_fallback() {
    // The language still rejects duplicate declarations. Fabricate both tables
    // here to lock down lookup priority independently of declaration validation.
    for valid_argument in [true, false] {
        let (mut config, mut symbols) = setup();
        let span = (0..8).into();
        let i32_type = symbols.get_base(DataType::Integer, 32, true);
        let symbol = FuncSymbol {
            constant: false,
            span: (0..0).into(),
            name: "choose".into(),
            params: vec![(i32_type, "x".into())],
            ret_type: Some(i32_type),
            generics: vec![],
            generic_map: HashMap::new(),
            attributes: Default::default(),
            exported: false,
        };
        let normal = symbols.functions.insert("choose".into(), symbol.clone());
        let mut generic = symbol;
        generic.generics.push("T".into());
        symbols.generics.functions.insert("choose".into(), generic);
        let argument = if valid_argument {
            integer("1")
        } else {
            TempExpr::Literal {
                kind: TempLiteralKind::Boolean,
                text: "true".into(),
            }
        };
        let call = TempExpr::Call {
            callee: TempCallee::Expr(Box::new((path("choose"), span))),
            args: vec![(argument, span)],
        };
        let expression = Expression::new(&mut config, (call, span), &mut symbols, None);
        if valid_argument {
            assert!(matches!(expression, Expression::FuncCallE(FuncCall {
                func: EnumBool::False(index), ..
            }, ..) if index == normal));
            assert!(!config.is_poisoned());
        } else {
            assert!(config.is_poisoned());
        }
        assert!(symbols.function_instances.is_empty());
    }
}

#[test]
fn member_call_resolves_interface_and_prepends_owner() {
    let (mut config, mut symbols) = setup();
    let span = (0..10).into();
    let i32_type = symbols.get_base(DataType::Integer, 32, true);
    let mut point = UnitType::empty();
    point.name = "Point".into();
    let point_type = symbols
        .types
        .insert("Point".into(), CompileType::Unit(point));
    symbols.globals.insert(
        "point".into(),
        (
            0,
            Rc::new(Variable {
                constant: false,
                read_count: Default::default(),
                declaration_span: (0..0).into(),
                name: "point".into(),
                var_type: point_type,
                invalid: false,
                constant_source: None,
                #[cfg(test)]
                init_val: Some(Box::new(Expression::null())),
            }),
        ),
    );
    let receiver_type = point_type.make_ref(&mut symbols, false);
    let index = symbols.interfaces.insert(
        "Point::get".into(),
        InterfaceSymbol {
            span: (0..0).into(),
            public: true,
            has_self: true,
            mutable: false,
            exported: false,
            owner: point_type,
            receiver_type: Some(receiver_type),
            attributes: Default::default(),
            generics: Vec::new(),
            generic_map: HashMap::new(),
            name: "get".into(),
            params: vec![(i32_type, "index".into())],
            ret_type: Some(i32_type),
        },
    );
    let member = TempExpr::Member {
        base: Box::new((path("point"), span)),
        indirect: false,
        name: "get".into(),
        name_span: span,
    };
    let call = TempExpr::Call {
        callee: TempCallee::Expr(Box::new((member, span))),
        args: vec![(integer("0"), span)],
    };

    let expression = Expression::new(&mut config, (call, span), &mut symbols, None);
    assert!(matches!(
        &expression,
        Expression::FuncCallE(FuncCall {
            callee: None,
            func: EnumBool::True(actual),
            args,
            ..
        }, ..) if *actual == index && args.len() == 2
            && matches!(&args[0], Expression::UnaryExprE(crate::ast::expression::UnaryExpr::Operator { op: crate::ast::expression::Operator::AddressOf, .. }, ..))
    ));
    assert_eq!(
        expression.type_inference(&mut config, &mut symbols),
        i32_type
    );
    assert!(config.error_handle().errors.is_empty());
}
