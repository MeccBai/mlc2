use super::*;
use mlc_core::ast::{
    TypeArena, TypeIndex,
    linear::{OperandInput, OperandSource, VariableId},
    types::{CompileType, ref_type::RefType},
};
use mlc_syntax::lexer::Span;

fn span() -> Span {
    (0..1).into()
}

fn integer(value: i128, bits: u32) -> OperandSource {
    OperandSource::WideInt {
        value,
        bits,
        span: span(),
    }
}

fn binary(op: Operator, left: OperandSource, right: OperandSource) -> OperandSource {
    OperandSource::Composite {
        operands: vec![left, right],
        operators: vec![op],
        span: span(),
    }
}

fn append(body: &mut LinearBody, source: OperandSource) -> Expr {
    body.append_operand(OperandInput {
        source,
        target: None,
        transfer: None,
    })
}

fn binding(name: &str, ty: TypeIndex) -> VariableId {
    VariableId {
        name: name.into(),
        ty,
        constant: false,
        declaration: span(),
    }
}

fn variable(id: VariableId) -> OperandSource {
    OperandSource::Result {
        value: ExprResult::Variable { id, span: span() },
        span: span(),
    }
}

#[test]
fn eliminates_entire_chain_of_unused_pure_local_declarations() {
    let mut body = LinearBody::default();
    let a = binding("a", TypeIndex::empty());
    let b = binding("b", TypeIndex::empty());
    let one = append(&mut body, integer(1, 32));
    let add = append(
        &mut body,
        binary(Operator::Add, variable(a.clone()), integer(2, 32)),
    );
    let discarded = append(&mut body, variable(b.clone()));
    body.statements_mut().extend([
        Stmt::Declare {
            binding: a,
            initializer: one,
        },
        Stmt::Declare {
            binding: b,
            initializer: add,
        },
        Stmt::Evaluate(discarded),
        Stmt::Return(None),
    ]);

    eliminate_dead_code(&mut body, &TypeArena::empty());

    assert_eq!(body.statements(), &[Stmt::Return(None)]);
    assert!(body.instruction_stream().is_empty());
}

#[test]
fn keeps_owned_bindings_and_trapping_expressions() {
    let mut types = TypeArena::empty();
    let owned = types.insert(
        "owned".into(),
        CompileType::Ref(RefType::new(TypeIndex::empty(), 1, true).owned()),
    );
    let mut body = LinearBody::default();
    let initializer = append(&mut body, integer(1, 32));
    let divide = append(
        &mut body,
        binary(Operator::Divide, integer(4, 32), integer(0, 32)),
    );
    body.insert_instructions_before(vec![(
        body.range(divide).start,
        ExprInst::CheckNonZero {
            divisor: ExprResult::WideInt {
                value: 0,
                bits: 32,
                span: span(),
            },
            span: span(),
        },
    )]);
    body.statements_mut().extend([
        Stmt::Declare {
            binding: binding("resource", owned),
            initializer,
        },
        Stmt::Evaluate(divide),
    ]);

    eliminate_dead_code(&mut body, &types);

    assert_eq!(body.statements().len(), 2);
    assert!(matches!(
        body.instructions(divide),
        [
            ExprInst::CheckNonZero { .. },
            ExprInst::Binary {
                op: Operator::Divide,
                ..
            },
        ]
    ));
}

#[test]
fn compacts_ranges_and_preserves_short_circuit_definitions() {
    let mut body = LinearBody::default();
    let discarded = append(
        &mut body,
        binary(Operator::Add, integer(1, 32), integer(2, 32)),
    );
    let condition = append(
        &mut body,
        binary(Operator::LogicalAnd, integer(0, 1), integer(1, 1)),
    );
    let unreachable_call = append(
        &mut body,
        OperandSource::Intrinsic {
            result_type: None,
            op: Intrinsic::Abort,
            values: Vec::new(),
            span: span(),
        },
    );
    body.statements_mut().extend([
        Stmt::Evaluate(discarded),
        Stmt::If {
            condition,
            then_branch: vec![Stmt::Return(None)],
            else_branch: Some(vec![Stmt::Return(None)]),
        },
        Stmt::Evaluate(unreachable_call),
    ]);
    assert_eq!(body.range(condition), 1..4);

    eliminate_dead_code(&mut body, &TypeArena::empty());

    assert!(matches!(body.statements(), [Stmt::If { .. }]));
    assert_eq!(body.range(condition), 0..3);
    assert!(matches!(body.instructions(condition), [
        ExprInst::Copy { dst: left, .. },
        ExprInst::ShortCircuit { target: 3, .. },
        ExprInst::Copy { dst: right, .. },
    ] if left == right));
    assert!(body.instructions(unreachable_call).is_empty());
}
