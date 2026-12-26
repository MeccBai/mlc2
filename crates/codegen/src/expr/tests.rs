use super::*;
use crate::ast::{config::FileId, types::base_type::DataType};
use crate::func::SymbolIr;
use crate::instruction::{InstructionBuffer, Operator};
use mlc_semantic::ast::linear::{
    Callee, ExprResult, LinearBody, OperandInput, OperandSource, VariableId,
};
use mlc_syntax::operators::Operator as AstOp;

fn setup(signed: bool) -> (PackageSymbolTable, TypeIndex) {
    let mut package = PackageSymbolTable::new();
    let id = FileId::from_target(0);
    package.register(id).unwrap();
    let ty = package
        .file_mut(id)
        .unwrap()
        .get_base(DataType::Integer, 32, signed);
    (package, ty)
}
fn literal(ty: TypeIndex, text: &str) -> OperandSource {
    let span = (0..0).into();
    OperandSource::Result {
        value: ExprResult::Const {
            literal: ConstValue {
                value: text.into(),
                ty,
            },
            span,
        },
        span,
    }
}

fn variable(name: &str, ty: TypeIndex) -> OperandSource {
    let span = (0..0).into();
    OperandSource::Result {
        value: ExprResult::Variable {
            id: VariableId {
                name: name.into(),
                ty,
                declaration: span,
                constant: false,
            },
            span,
        },
        span,
    }
}

fn input(source: OperandSource, target: Option<TypeIndex>) -> OperandInput {
    OperandInput {
        source,
        target,
        transfer: None,
    }
}

fn emit(
    start: usize,
    source: OperandSource,
    symbols: &PackageSymbolTable,
    bindings: &ExpressionBindings,
) -> (usize, LlvmValue) {
    let mut body = LinearBody::default();
    let range = body.append_operand(input(source, None));
    let (next, value, _, _) = IrGenerator::emit_expression_range(
        start,
        &body,
        range,
        symbols,
        bindings,
        &Default::default(),
        None,
    );
    (next, value)
}

#[test]
fn reference_index_loads_pointer_and_uses_single_gep_index() {
    let (mut package, element) = setup(true);
    let symbols = package.file_mut(FileId::from_target(0)).unwrap();
    let reference = crate::ast::types::ref_type::RefType::new(element, 1, true);
    let ty = symbols.types.insert(
        reference.format(&symbols.types),
        CompileType::Ref(reference),
    );
    let bindings = HashMap::from([(
        "pointer".into(),
        LlvmValue {
            code: vec![],
            ty: LlvmType::Ptr,
            reg: Some(0),
            in_reg: false,
        },
    )]);
    let expr = OperandSource::Index {
        base: Box::new(variable("pointer", ty)),
        index: Box::new(input(literal(element, "2"), None)),
        owner: element,
        element_type: element,
        through_ref: true,
        writable: true,
        span: (0..0).into(),
    };
    let (_, value) = emit(1, expr, &package, &bindings);
    assert!(matches!(
        value.code.first(),
        Some(Instruction::Load {
            pointer: IrValue::Reg(0),
            ..
        })
    ));
    assert!(value.code.iter().any(|instruction| matches!(instruction,
        Instruction::Gep { ty: LlvmType::Int(32), indices, .. } if indices.len() == 1)));
}
fn composite(operands: Vec<OperandSource>, operators: Vec<AstOp>) -> OperandSource {
    OperandSource::Composite {
        operands,
        operators,
        span: (0..0).into(),
    }
}

fn expr(ty: TypeIndex, ops: Vec<AstOp>) -> OperandSource {
    composite(["20", "3", "2"].map(|v| literal(ty, v)).into(), ops)
}
fn operations(value: &LlvmValue) -> Vec<Operator> {
    value
        .code
        .iter()
        .filter_map(|i| match i {
            Instruction::Operation { op, .. } => Some(*op),
            _ => None,
        })
        .collect()
}

#[test]
fn precedence_climbing_and_associativity() {
    let (package, ty) = setup(true);
    let (_, value) = emit(
        5,
        expr(ty, vec![AstOp::Add, AstOp::Multiply]),
        &package,
        &HashMap::new(),
    );
    assert_eq!(operations(&value), vec![Operator::Mul, Operator::Add]);
    let (next, value) = emit(
        5,
        expr(ty, vec![AstOp::Subtract, AstOp::Subtract]),
        &package,
        &HashMap::new(),
    );
    assert_eq!(operations(&value), vec![Operator::Sub, Operator::Sub]);
    assert_eq!(value.reg, Some(next - 1));
    assert!(value.in_reg);
    let targets: Vec<_> = value
        .code
        .iter()
        .filter_map(|i| match i {
            Instruction::Alloca { target, .. }
            | Instruction::Load { target, .. }
            | Instruction::Operation { target, .. } => Some(*target),
            _ => None,
        })
        .collect();
    assert_eq!(
        targets
            .iter()
            .copied()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        targets.len()
    );
}

#[test]
fn immediate_arithmetic_avoids_spills_and_retains_required_division_guards() {
    let (package, ty) = setup(true);
    let bindings = HashMap::from([(
        "x".into(),
        LlvmValue {
            code: vec![],
            ty: LlvmType::Int(32),
            reg: Some(0),
            in_reg: true,
        },
    )]);
    let checked = |op, divisor| {
        let numerator = composite(
            vec![variable("x", ty), literal(ty, "17"), literal(ty, "2")],
            vec![AstOp::Multiply, AstOp::Add],
        );
        let mut body = LinearBody::default();
        body.guard_divide = true;
        let range = body.append_operand(input(composite(vec![numerator, divisor], vec![op]), None));
        IrGenerator::emit_expression_range(
            1,
            &body,
            range,
            &package,
            &bindings,
            &Default::default(),
            None,
        )
        .1
        .code
    };
    for op in [AstOp::Remainder, AstOp::Divide] {
        let code = checked(op.clone(), literal(ty, "1000003"));
        assert_eq!(code.len(), 3, "{code:?}");
        for (instruction, expected) in code.iter().zip([17, 2, 1000003]) {
            assert!(matches!(instruction, Instruction::Operation {
                rhs: IrValue::Integer(value), ..
            } if *value == expected));
        }
        for (rhs, guards) in [(literal(ty, "-1"), 1), (variable("x", ty), 2)] {
            let code = checked(op.clone(), rhs);
            assert_eq!(
                code.iter()
                    .filter(|inst| matches!(inst, Instruction::ConditionalBranch { .. }))
                    .count(),
                guards
            );
        }
    }
}

#[test]
fn grouping_and_unsigned_operations() {
    let (package, ty) = setup(false);
    let group = composite(vec![literal(ty, "20"), literal(ty, "3")], vec![AstOp::Add]);
    let expression = composite(vec![group, literal(ty, "2")], vec![AstOp::Divide]);
    let (_, value) = emit(0, expression, &package, &HashMap::new());
    assert_eq!(operations(&value), vec![Operator::Add, Operator::UDiv]);
}

#[test]
fn variable_binding_is_loaded_without_replaying_initialization() {
    let (package, ty) = setup(true);
    let mut bindings = HashMap::new();
    bindings.insert(
        "a".into(),
        LlvmValue {
            code: vec![Instruction::Unreachable],
            ty: LlvmType::Int(32),
            reg: Some(1),
            in_reg: false,
        },
    );
    let expression = composite(vec![variable("a", ty), literal(ty, "2")], vec![AstOp::Add]);
    let (_, value) = emit(2, expression, &package, &bindings);
    assert!(matches!(
        value.code[0],
        Instruction::Load {
            pointer: IrValue::Reg(1),
            ..
        }
    ));
    assert!(!value.code.contains(&Instruction::Unreachable));
}

#[test]
fn invalid_llvm_operations_and_overflow_are_collected() {
    let (package, ty) = setup(true);
    let bindings = HashMap::new();
    let invalid_operands = expr(ty, vec![AstOp::LogicalAnd, AstOp::LogicalOr]);
    let literal = literal(ty, "1");
    let mut handle = crate::error::GenerationErrorHandle::default();
    for (start, expression) in [(0, invalid_operands), (usize::MAX, literal)] {
        assert!(
            handle
                .collect("invalid expression", || {
                    emit(start, expression, &package, &bindings)
                })
                .is_none()
        );
    }
    let errors = handle.finish(()).unwrap_err();
    assert_eq!(errors.errors.len(), 2);
    assert!(
        errors
            .errors
            .iter()
            .all(|error| error.kind == crate::error::GenerationErrorKind::Internal)
    );
}

#[test]
fn nested_short_circuit_and_float_pass_llvm_verification() {
    let (mut package, _) = setup(true);
    let bool_ty =
        package
            .file_mut(FileId::from_target(0))
            .unwrap()
            .get_base(DataType::Boolean, 8, false);
    let nested = composite(
        vec![literal(bool_ty, "true"), literal(bool_ty, "false")],
        vec![AstOp::LogicalOr],
    );
    let expression = composite(
        vec![literal(bool_ty, "false"), nested],
        vec![AstOp::LogicalAnd],
    );
    let (_, value) = emit(0, expression, &package, &HashMap::new());
    assert_eq!(
        value
            .code
            .iter()
            .filter(|i| matches!(i, Instruction::ConditionalBranch { .. }))
            .count(),
        2
    );
    assert!(operations(&value).is_empty());
    let mut buffer = InstructionBuffer {
        instructions: value.code,
    };
    buffer.push(Instruction::Return {
        value: Some(TypedValue {
            ty: value.ty,
            value: IrValue::Reg(value.reg.unwrap()),
        }),
    });
    let bool_ir = format!("define i1 @logic() {{\n{}\n}}", buffer.format());
    let float_ty =
        package
            .file_mut(FileId::from_target(0))
            .unwrap()
            .get_base(DataType::Float, 32, true);
    let float_expr = composite(
        vec![literal(float_ty, "1.25"), literal(float_ty, "2.5")],
        vec![AstOp::Add],
    );
    let (_, value) = emit(0, float_expr, &package, &HashMap::new());
    assert_eq!(operations(&value), vec![Operator::FAdd]);
    let mut buffer = InstructionBuffer {
        instructions: value.code,
    };
    buffer.push(Instruction::Return {
        value: Some(TypedValue {
            ty: value.ty,
            value: IrValue::Reg(value.reg.unwrap()),
        }),
    });
    let ir = format!(
        "{bool_ir}\ndefine float @floating() {{\n{}\n}}",
        buffer.format()
    );
    let compiler =
        crate::llvm::IrCompiler::init(mlc_manifest::Target::default().triplet()).unwrap();
    let path = std::env::temp_dir().join(format!("mlc2-expr-control-{}.obj", std::process::id()));
    compiler.emit(ir, &path).unwrap();
    std::fs::remove_file(path).unwrap();
}

#[test]
fn generated_arithmetic_passes_llvm_verification() {
    let (package, ty) = setup(true);
    let (_, value) = emit(
        0,
        expr(ty, vec![AstOp::Add, AstOp::Multiply]),
        &package,
        &HashMap::new(),
    );
    let result = value.reg.unwrap();
    let mut buffer = InstructionBuffer {
        instructions: value.code,
    };
    buffer.push(Instruction::Return {
        value: Some(TypedValue {
            ty: value.ty,
            value: IrValue::Reg(result),
        }),
    });
    let ir = format!("define i32 @main() {{\n{}\n}}", buffer.format());
    let compiler =
        crate::llvm::IrCompiler::init(mlc_manifest::Target::default().triplet()).unwrap();
    let path = std::env::temp_dir().join(format!("mlc2-expr-{}.obj", std::process::id()));
    compiler.emit(ir, &path).unwrap();
    std::fs::remove_file(path).unwrap();
}

#[test]
fn array_index_and_call_pass_llvm_verification() {
    use crate::ast::{function::FuncSymbol, types::ListType};
    let (mut package, ty) = setup(true);
    let symbols = package.file_mut(FileId::from_target(0)).unwrap();
    let array_ty = symbols
        .types
        .insert("array".into(), CompileType::List(ListType::new(ty, 2)));
    let symbol = FuncSymbol {
        environment: 0,
        contract: Default::default(),
        parameter_bindings: Vec::new(),
        const_generics: vec![],
        macro_reads: Default::default(),
        const_instance: None,
        const_signature: None,
        constant: false,
        span: (0..0).into(),
        name: "f".into(),
        params: vec![(ty, "x".into())],
        ret_type: Some(ty),
        generics: vec![],
        generic_map: HashMap::new(),
        attributes: std::collections::HashSet::new(),
        exported: false,
    };
    let func = symbols.functions.insert("f".into(), symbol);
    let span = (0..0).into();
    let array = OperandSource::Aggregate {
        owner: array_ty,
        structure: false,
        values: vec![
            input(literal(ty, "3"), Some(ty)),
            input(literal(ty, "7"), Some(ty)),
        ],
        span,
    };
    let argument = OperandSource::Index {
        base: Box::new(array),
        index: Box::new(input(literal(ty, "1"), None)),
        owner: array_ty,
        element_type: ty,
        through_ref: false,
        writable: false,
        span,
    };
    let expression = OperandSource::Call {
        result_type: Some(ty),
        callee: Callee::Function(func),
        pipeline: false,
        values: vec![input(argument, Some(ty))],
        span,
    };
    let (_, value) = emit(0, expression, &package, &HashMap::new());
    assert!(matches!(
        value
            .code
            .iter()
            .rfind(|instruction| !matches!(instruction, Instruction::Location { .. })),
        Some(Instruction::MappedCall { .. })
    ));
    let mut buffer = InstructionBuffer {
        instructions: value.code,
    };
    buffer.push(Instruction::Return {
        value: Some(TypedValue {
            ty: value.ty,
            value: IrValue::Reg(value.reg.unwrap()),
        }),
    });
    let decl = package
        .get_function(func, false)
        .llvm_func(&package)
        .unwrap();
    let ir = format!("{decl}\ndefine i32 @main() {{\n{}\n}}", buffer.format());
    let compiler =
        crate::llvm::IrCompiler::init(mlc_manifest::Target::default().triplet()).unwrap();
    let path = std::env::temp_dir().join(format!("mlc2-expr-array-{}.obj", std::process::id()));
    compiler.emit(ir, &path).unwrap();
    std::fs::remove_file(path).unwrap();
}
