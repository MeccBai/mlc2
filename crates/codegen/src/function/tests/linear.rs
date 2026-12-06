use super::parse;
use crate::ast::expression::operators::Operator;
use crate::ast::linear::{ExprInst, ExprResult, Stmt};

#[test]
fn mutable_reference_from_val_still_dereferences_to_a_place() {
    let (ast, _package) =
        parse("func main() -> i32 { var x = 1; val r = @mut x; $r = 2; return $r; }");
    let body = ast.body[0].eir().unwrap();
    let [
        _,
        Stmt::Declare { initializer, .. },
        Stmt::Assign { left, .. },
        _,
    ] = body.statements()
    else {
        panic!("unexpected statements: {:?}", body.statements());
    };
    assert!(matches!(
        body.instructions(*initializer),
        [ExprInst::RefOf { mutable: true, dst, .. },
         ExprInst::Result { value: ExprResult::TypedValue(result), .. }] if dst == result
    ));
    assert!(matches!(
        body.instructions(*left),
        [ExprInst::DerefAddress { dst, .. },
         ExprInst::Result { value: ExprResult::TypedPlace(place), .. }] if dst == place && place.writable
    ));
}

#[test]
fn assignment_keeps_separate_contiguous_ranges() {
    let source = "func main() -> i32 { var x = 1; x = x + 2 * 3; return x; }";
    let (ast, _package) = parse(source);
    let body = ast.body[0].eir().unwrap();
    let [
        Stmt::Declare { initializer, .. },
        Stmt::Assign { left, right, .. },
        Stmt::Return(Some(ret)),
    ] = body.statements()
    else {
        panic!("unexpected statements: {:?}", body.statements())
    };
    assert_eq!(initializer.range(), 0..1);
    assert_eq!(initializer.range().end, left.range().start);
    assert_eq!(left.range().end, right.range().start);
    assert_eq!(right.range().end, ret.range().start);
    let offset = source.find("x = x").unwrap();
    assert!(matches!(
        body.instructions(*left),
        [ExprInst::Result { value: ExprResult::Variable { span, .. }, .. }]
            if *span == (offset..offset + 1).into()
    ));
    assert!(matches!(
        body.instructions(*right),
        [ExprInst::Read { dst: left, .. },
         ExprInst::Binary { dst: product, op: Operator::Multiply, .. },
         ExprInst::Binary { dst: sum, left: ExprResult::Value(lhs), op: Operator::Add,
             right: ExprResult::Value(rhs) },
         ExprInst::Result { value: ExprResult::Value(result), .. }]
            if left == lhs && product == rhs && sum == result
    ));
    assert_eq!(body.temp_count(), 3);
}

#[test]
fn short_circuit_uses_forward_offsets_in_the_same_range() {
    let (ast, _package) =
        parse("func check(a:bool, b:bool, c:bool) -> bool { return (a || b) && c; }");
    let body = ast.body[0].eir().unwrap();
    let [Stmt::Return(Some(expr))] = body.statements() else {
        panic!("return expected")
    };
    let branches = body
        .instructions(*expr)
        .iter()
        .enumerate()
        .filter_map(|(offset, inst)| match inst {
            ExprInst::ShortCircuit { when, target, .. } => Some((offset, *when, *target)),
            _ => None,
        })
        .collect::<Vec<_>>();
    let [(or, true, after_or), (and, false, after_and)] = branches.as_slice() else {
        panic!("expected OR followed by AND, got {branches:?}")
    };
    assert!(*or < *after_or && *after_or <= *and && *and < *after_and);
    assert!(expr.range().contains(after_and));
}

#[test]
fn expression_statements_preserve_resolved_leaf_operands() {
    let source = "func main(x:i32) { x; 1; \"text\"; }";
    let (ast, _) = parse(source);
    let body = ast.body[0].eir().unwrap();
    let [
        Stmt::Evaluate(variable),
        Stmt::Evaluate(integer),
        Stmt::Evaluate(string),
    ] = body.statements()
    else {
        panic!("expected three expression statements");
    };
    assert!(matches!(
        body.instructions(*variable),
        [ExprInst::Result { value: ExprResult::Variable { id, span }, .. }]
            if id.name == "x" && &source[span.into_range()] == "x"
    ));
    assert!(matches!(
        body.instructions(*integer),
        [ExprInst::Result { value: ExprResult::Const { literal, .. }, .. }]
            if literal.value == "1"
    ));
    assert!(matches!(
        body.instructions(*string).first(),
        Some(ExprInst::Initialize { init: crate::ast::linear::Init::String { value, .. }, .. })
            if value == "text"
    ));
}

#[test]
fn calls_aggregates_and_enum_payloads_have_distinct_instructions() {
    let (ast, _) = parse(
        "unit Pair { pub x:i32; }; enum Flag(i8){On(1)}; func sink(x:i32) {} func main(flag:Flag)->i8 { sink(1); Pair{2}; [3,4]; return flag.value(); }",
    );
    let body = ast.body.last().unwrap().eir().unwrap();
    let [
        Stmt::Evaluate(call),
        Stmt::Evaluate(unit),
        Stmt::Evaluate(array),
        Stmt::Return(Some(payload)),
    ] = body.statements()
    else {
        panic!("unexpected statements: {:?}", body.statements());
    };
    assert!(
        body.instructions(*call)
            .iter()
            .any(|instruction| matches!(instruction, ExprInst::Call { .. }))
    );
    for (value, structure) in [(*unit, true), (*array, false)] {
        assert!(body.instructions(value).iter().any(|instruction| matches!(
            instruction,
            ExprInst::Initialize { init: crate::ast::linear::Init::Aggregate { structure: actual, .. }, .. } if *actual == structure
        )));
    }
    assert!(matches!(
        body.instructions(*payload),
        [ExprInst::EnumPayload { dst, .. }, ExprInst::Result { value: ExprResult::TypedValue(result), .. }] if dst == result
    ));
}
