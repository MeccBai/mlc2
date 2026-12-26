use super::parse;
use crate::ast::linear::{ExprInst, ExprResult, Stmt};
use mlc_syntax::operators::Operator;

#[test]
fn mutable_reference_from_val_still_dereferences_to_a_place() {
    let (ast, _package) =
        parse("func main() -> i32 { var x = 1; val r = @mut x; $r = 2; return $r; }");
    let body = ast.body[0].elir().unwrap();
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
        (body.instructions(*initializer), body.result(*initializer)),
        ([ExprInst::MutRefOf { dst, .. }], ExprResult::TypedValue(result)) if dst == result
    ));
    assert!(matches!(
        (body.instructions(*left), body.result(*left)),
        ([ExprInst::DerefAddress { dst, .. }], ExprResult::TypedPlace(place)) if dst == place && place.writable
    ));
}

#[test]
fn assignment_keeps_separate_contiguous_ranges() {
    let source = "func main() -> i32 { var x = 1; x = x + 2 * 3; return x; }";
    let (ast, _package) = parse(source);
    let body = ast.body[0].elir().unwrap();
    let [
        Stmt::Declare { initializer, .. },
        Stmt::Assign { left, right, .. },
        Stmt::Return(Some(ret)),
    ] = body.statements()
    else {
        panic!("unexpected statements: {:?}", body.statements())
    };
    assert_eq!(body.range(*initializer), 0..0);
    assert_eq!(body.range(*initializer).end, body.range(*left).start);
    assert_eq!(body.range(*left).end, body.range(*right).start);
    assert_eq!(body.range(*right).end, body.range(*ret).start);
    let offset = source.find("x = x").unwrap();
    assert!(matches!(
        body.result(*left),
        ExprResult::Variable { span, .. }
            if *span == (offset..offset + 1).into()
    ));
    assert!(matches!(
        (body.instructions(*right), body.result(*right)),
        ([ExprInst::Read { dst: left, .. },
         ExprInst::Binary { dst: product, op: Operator::Multiply, .. },
         ExprInst::Binary { dst: sum, left: ExprResult::Value(lhs), op: Operator::Add,
             right: ExprResult::Value(rhs) }],
         ExprResult::Value(result))
            if left == lhs && product == rhs && sum == result
    ));
    assert_eq!(body.temp_count(), 3);
}

#[test]
fn short_circuit_uses_forward_offsets_in_the_same_range() {
    let (ast, _package) =
        parse("func verify(a:bool, b:bool, c:bool) -> bool { return (a || b) && c; }");
    let body = ast.body[0].elir().unwrap();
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
    assert_eq!(*after_and, body.range(*expr).end);
}

#[test]
fn expression_statements_preserve_resolved_leaf_operands() {
    let source = "func main(x:i32) { x; 1; \"text\"; }";
    let (ast, _) = parse(source);
    let body = ast.body[0].elir().unwrap();
    let [
        Stmt::Evaluate(variable),
        Stmt::Evaluate(integer),
        Stmt::Evaluate(string),
    ] = body.statements()
    else {
        panic!("expected three expression statements");
    };
    assert!(matches!(
        body.result(*variable),
        ExprResult::Variable { id, span, .. }
            if id.name == "x" && &source[span.into_range()] == "x"
    ));
    assert!(matches!(
        body.result(*integer),
        ExprResult::Const { literal, .. }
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
    let body = ast.body.last().unwrap().elir().unwrap();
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
        (body.instructions(*payload), body.result(*payload)),
        ([ExprInst::EnumPayload { dst, .. }], ExprResult::TypedValue(result)) if dst == result
    ));
}

#[test]
fn nested_aggregate_fields_emit_typed_instructions_before_initialization() {
    let (ast, package) = parse(
        "unit Pair { pub x:i64; }; func main(x:i64)->bool { if (Pair{x+(1+2)}.x > 0) { return true; } return false; }",
    );
    let ir = super::FunctionGenerator::generate(&ast.body[0], &package).ir;
    assert!(
        ir.contains("add i64") && ir.contains("icmp sgt i64"),
        "{ir}"
    );
}

#[test]
fn declared_array_initialization_resolves_direct_and_indirect_calls() {
    let source = "func id(x:i64)->i64{return x;} func main(f:func(i64)->i64){var a:[i64:4]=[id(1),function_call(f,2),4294967296];}";
    let (ast, _) = parse(source);
    let body = ast.body.last().unwrap().elir().unwrap();
    let [Stmt::Declare { initializer, .. }] = body.statements() else {
        panic!("expected an array declaration");
    };
    let instructions = body.instructions(*initializer);
    assert_eq!(
        &source[body.span(*initializer).into_range()],
        "[id(1),function_call(f,2),4294967296]"
    );
    assert!(
        instructions
            .iter()
            .any(|inst| matches!(inst, ExprInst::Call { .. }))
    );
    assert!(instructions.iter().any(|inst| matches!(
        inst,
        ExprInst::Call {
            callee: crate::ast::linear::Callee::Indirect { .. },
            ..
        }
    )));
    assert!(matches!(
        instructions.last(),
        Some(ExprInst::Initialize { .. })
    ));
}

#[test]
fn terminal_aggregate_initializers_write_directly_to_the_destination() {
    let (ast, package) =
        parse("func main()->i32 { var a = [1,2]; a = [a[1],a[0]]; return a[0]*10+a[1]; }");
    let ir = super::FunctionGenerator::generate(&ast.body[0], &package).ir;
    assert_eq!(ir.matches("alloca [2 x i32]").count(), 1, "{ir}");
}

#[test]
fn indirect_return_writes_into_a_fresh_binding() {
    let (ast, package) = parse(
        "func make()->[i32:5] { return [1,2,3,4,5]; } func main()->i32 { var a = make(); return a[1]; }",
    );
    let ir = super::FunctionGenerator::generate(ast.body.last().unwrap(), &package).ir;
    assert_eq!(ir.matches("alloca [5 x i32]").count(), 1, "{ir}");
    assert!(ir.contains("sret([5 x i32])"), "{ir}");
}

#[test]
fn short_circuit_uses_fresh_boolean_binding_as_its_merge_slot() {
    let (ast, package) =
        parse("func main(a:bool,b:bool)->bool { var result=a && b; return result; }");
    let ir = super::FunctionGenerator::generate(&ast.body[0], &package).ir;
    assert_eq!(ir.matches("alloca i1").count(), 4, "{ir}");
}

#[test]
fn root_borrows_and_subrefs_keep_distinct_sources() {
    let (ast, _) = parse("func main(){var a=[1,2]; val p=@mut a[1]; @p; @a[0]; @mut $p;}");
    let body = ast.body[0].elir().unwrap();
    let [
        _,
        Stmt::Declare { initializer, .. },
        Stmt::Evaluate(root),
        Stmt::Evaluate(index),
        Stmt::Evaluate(reborrow),
    ] = body.statements()
    else {
        panic!("unexpected statements: {:?}", body.statements());
    };
    assert!(matches!(body.instructions(*initializer),
        [.., ExprInst::IndexAddress { dst, .. }, ExprInst::SubRef {
            place: ExprResult::TypedPlace(place), mutable: true, ..
        }] if place == dst));
    assert!(matches!(
        body.instructions(*root),
        [ExprInst::RefOf {
            place: ExprResult::Variable { .. },
            ..
        }]
    ));
    assert!(matches!(body.instructions(*index),
        [.., ExprInst::IndexAddress { dst, .. }, ExprInst::SubRef {
            place: ExprResult::TypedPlace(place), mutable: false, ..
        }] if place == dst));
    assert!(matches!(body.instructions(*reborrow),
        [.., ExprInst::DerefAddress { dst, .. }, ExprInst::SubRef {
            place: ExprResult::TypedPlace(place), mutable: true, ..
        }] if place == dst));
}

#[test]
fn grouped_index_and_member_form_one_mutable_place() {
    let source = "unit Point{pub x:i32;};func main(){var a=[Point{1}]; @mut (a[0].x);}";
    let (ast, _) = parse(source);
    let body = ast.body[0].elir().unwrap();
    let [Stmt::Declare { .. }, Stmt::Evaluate(expr)] = body.statements() else {
        panic!("expected a declaration and a projection");
    };
    assert!(matches!(
        body.instructions(*expr),
        [.., ExprInst::MemberAddress { dst, .. }, ExprInst::SubRef { place: ExprResult::TypedPlace(place), mutable: true, .. }]
            if dst == place && place.writable
    ));
    assert_eq!(&source[body.span(*expr).into_range()], "@mut (a[0].x)");
}

#[test]
fn boolean_condition_widens_a_nested_immediate_integer_before_lowering() {
    let (ast, package) =
        parse("func main(x:i64)->bool { if (x + (1+2) > 9) { return true; } return false; }");
    let ir = super::FunctionGenerator::generate(&ast.body[0], &package).ir;
    assert!(
        ir.contains("add i64") && ir.contains("icmp sgt i64"),
        "{ir}"
    );
    assert!(
        ir.lines().any(|line| line.contains("add i64 ") && line.ends_with(", 3")),
        "{ir}"
    );
    assert!(!ir.contains("store i64 3,"), "{ir}");
}
