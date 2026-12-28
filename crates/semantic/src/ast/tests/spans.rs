use super::*;
use crate::ast::{
    linear::{ExprResult, OperandInput, OperandSource},
    statement::{Binding, Statement},
};

fn declaration<'a>(ast: &'a AnalyzedAst, name: &str) -> (&'a Binding, &'a OperandInput) {
    main_body(ast)
        .iter()
        .find_map(|statement| match statement {
            Statement::VariableDecl(binding, initializer) if binding.name == name => {
                Some((binding.as_ref(), initializer))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing binding {name}"))
}

fn operand_span(operand: &OperandSource) -> crate::lexer::Span {
    match operand {
        OperandSource::Result { span, .. }
        | OperandSource::Composite { span, .. }
        | OperandSource::Call { span, .. }
        | OperandSource::Repack { span, .. }
        | OperandSource::BoundCall { span, .. }
        | OperandSource::IndirectCall { span, .. }
        | OperandSource::Intrinsic { span, .. }
        | OperandSource::Member { span, .. }
        | OperandSource::Index { span, .. }
        | OperandSource::Unary { span, .. }
        | OperandSource::Aggregate { span, .. }
        | OperandSource::String { span, .. } => *span,
        other => panic!("unexpected initializer: {other:?}"),
    }
}

fn fragments<'a>(operand: &OperandSource, source: &'a str, result: &mut Vec<&'a str>) {
    let span = operand_span(operand);
    assert!(span.start < span.end, "missing source range: {operand:?}");
    result.push(&source[span.into_range()]);
    match operand {
        OperandSource::Composite { operands, .. } => {
            for operand in operands {
                fragments(operand, source, result);
            }
        }
        OperandSource::Call { values, .. } | OperandSource::Aggregate { values, .. } => {
            for value in values {
                fragments(&value.source, source, result);
            }
        }
        OperandSource::Unary { input, .. } | OperandSource::Member { base: input, .. } => {
            fragments(input, source, result)
        }
        OperandSource::Index { base, index, .. } => {
            fragments(base, source, result);
            fragments(&index.source, source, result);
        }
        _ => {}
    }
}

#[test]
fn source_expressions_keep_nested_and_per_reference_spans() {
    let source = "unit Point{pub x:i32;}; func identity(x:i32)->i32{return x;} func main(){var a=1;var first=a;var second=a;var arithmetic=identity(a)+a*(a-1);var items:[i32:2]=[a,3];var indexed=items[0];var negated=-a;var point=Point{a};var field=point.x;}";
    let ast = valid(source);
    let first = operand_span(&declaration(&ast, "first").1.source);
    let second = operand_span(&declaration(&ast, "second").1.source);
    assert_eq!(&source[first.into_range()], "a");
    assert_eq!(&source[second.into_range()], "a");
    assert_ne!(first, second);
    for name in ["first", "second"] {
        let OperandSource::Result {
            value: ExprResult::Variable { id, .. },
            ..
        } = &declaration(&ast, name).1.source
        else {
            panic!("expected variable reference");
        };
        assert_eq!(id.name, "a");
    }
    assert_eq!(
        &source[declaration(&ast, "a").0.declaration_span.into_range()],
        "a"
    );
    for (name, expected) in [
        ("arithmetic", "identity(a)+a*(a-1)"),
        ("indexed", "items[0]"),
        ("negated", "-a"),
        ("point", "Point{a}"),
        ("field", "point.x"),
    ] {
        let expression = &declaration(&ast, name).1.source;
        assert_eq!(
            &source[operand_span(expression).into_range()],
            expected,
            "{name}"
        );
        let mut ranges = Vec::new();
        fragments(expression, source, &mut ranges);
        if name == "arithmetic" {
            assert!(ranges.contains(&"identity(a)"));
            assert!(ranges.contains(&"(a-1)"));
        }
    }
}

#[test]
fn folding_and_numeric_normalization_keep_use_site_ranges() {
    let source = "func main(){const original=7;var copied=original;var sum=1+2*3;var wide:i64=4294967296;var numbers:[i64:2]=[4294967296,7];}";
    let ast = valid(source);
    for (name, expected) in [
        ("copied", "original"),
        ("sum", "1+2*3"),
        ("wide", "4294967296"),
    ] {
        let (binding, _) = declaration(&ast, name);
        let (body, initializer) = ast
            .body
            .iter()
            .find_map(|function| {
                let body = function.elir().ok()?;
                body.statements()
                    .iter()
                    .find_map(|statement| match statement {
                        crate::ast::linear::Stmt::Declare {
                            binding: id,
                            initializer,
                        } if id.name == binding.name => Some((body, *initializer)),
                        _ => None,
                    })
            })
            .expect("ELIR declaration");
        assert_eq!(&source[body.span(initializer).into_range()], expected);
    }
}

#[test]
fn functions_and_generic_instances_use_definition_ranges() {
    let generic = "func<T> identity(x:T)->T{return x;}";
    let method = "pub func get($mut self, offset:i32)->i32{return self->x+offset;}";
    let source = format!(
        "unit Point{{pub x:i32;}}; {generic} impl Point {{ {method} }} func main(){{var a=identity(1);var b=identity(1.5);var p=Point{{1}};var x=p.get(2);}}"
    );
    let ast = valid(&source);
    let instances: Vec<_> = ast
        .body
        .iter()
        .filter_map(|function| match function {
            Function::Func(function)
                if ast
                    .symbols
                    .functions
                    .get(function.symbol)
                    .name
                    .contains("identity") =>
            {
                Some(function)
            }
            _ => None,
        })
        .collect();
    assert_eq!(instances.len(), 2);
    for instance in instances {
        assert_eq!(&source[instance.span.into_range()], generic);
        let [parameter] = instance.elir.as_ref().unwrap().parameters() else {
            panic!("expected one generic instance parameter");
        };
        assert_eq!(parameter.name, "x");
        assert_eq!(&source[parameter.declaration.into_range()], "x");
        assert_eq!(
            ast.symbols.functions.get(instance.symbol).span,
            instance.span
        );
    }
    let template = ast
        .symbols
        .generics
        .functions
        .value_by_ident("identity".into())
        .unwrap();
    assert_eq!(&source[template.span.into_range()], generic);
    for function in &ast.body {
        assert!(function.span().start < function.span().end);
        if let Function::Interface(function) = function {
            assert_eq!(&source[function.span.into_range()], method);
            let [receiver, offset] = function.elir.as_ref().unwrap().parameters() else {
                panic!("expected the receiver and explicit parameter");
            };
            assert_eq!(receiver.name, "self");
            assert_eq!(&source[receiver.declaration.into_range()], "self");
            assert_eq!(offset.name, "offset");
            assert_eq!(&source[offset.declaration.into_range()], "offset");
            assert_eq!(
                ast.symbols.interfaces.get(function.symbol).span,
                function.span
            );
        }
    }
}

#[test]
fn pipeline_calls_retain_each_lowered_expression_range() {
    let source = "func id(x:i32)->i32{return x;}func main(){var result=1 | id | id;}";
    let ast = valid(source);
    let expression = &declaration(&ast, "result").1.source;
    assert_eq!(
        &source[operand_span(expression).into_range()],
        "1 | id | id"
    );
    let OperandSource::Call { values: outer, .. } = expression else {
        panic!()
    };
    assert_eq!(
        &source[operand_span(&outer[0].source).into_range()],
        "1 | id"
    );
    let OperandSource::Call { values: inner, .. } = &outer[0].source else {
        panic!()
    };
    assert_eq!(&source[operand_span(&inner[0].source).into_range()], "1");
}

#[test]
fn unicode_literals_and_following_expressions_use_byte_ranges() {
    let source = "func main(){var text=\"中文\";var count=str::len(text);}";
    let ast = valid(source);
    assert_eq!(
        &source[operand_span(&declaration(&ast, "text").1.source).into_range()],
        "\"中文\""
    );
    assert_eq!(
        &source[operand_span(&declaration(&ast, "count").1.source).into_range()],
        "str::len(text)"
    );
}

#[test]
fn generic_interfaces_share_the_template_range() {
    let definition = "api func<T> id(x:T)->T{return x;}";
    let source = format!(
        "export unit Base{{}};impl Base {{ {definition} }} func main(){{var a=Base::id(1);var b=Base::id(1.5);}}"
    );
    let ast = valid(&source);
    let instances: Vec<_> = ast
        .body
        .iter()
        .filter_map(|function| match function {
            Function::Interface(function) => Some(function),
            _ => None,
        })
        .collect();
    assert_eq!(instances.len(), 2);
    for instance in instances {
        assert_eq!(&source[instance.span.into_range()], definition);
        assert_eq!(
            ast.symbols.interfaces.get(instance.symbol).span,
            instance.span
        );
    }
}
