use super::*;
use crate::instruction::{Condition, FloatCondition, Operator as IrOp};
use mlc_syntax::operators::Operator as AstOp;

impl Expander<'_> {
    pub(super) fn binary(&mut self, mut left: Input, op: &AstOp, mut right: Input) -> Lowered {
        let (ty, signed) = if left.value.ty == right.value.ty && left.signed == right.signed {
            (left.value.ty.clone(), left.signed)
        } else if op.is_comparison() {
            use LlvmType::*;
            match (&left.value.ty, &right.value.ty) {
                (Int(1), _) | (_, Int(1)) => fail("Cannot compare bool with a number"),
                (Int(a), Int(b)) => {
                    // An unsigned operand needs an extra sign bit in a signed comparison.
                    let signed = left.signed || right.signed;
                    let width = (a + u32::from(signed && !left.signed))
                        .max(b + u32::from(signed && !right.signed));
                    (Int(width), signed)
                }
                (Int(_) | Float | Double, Int(_) | Float | Double) => (Double, true),
                _ => fail("Invalid comparison operands"),
            }
        } else {
            fail("Checked expression has inconsistent lowering types");
        };
        let float = matches!(ty, LlvmType::Float | LlvmType::Double);
        if !float && !matches!(ty, LlvmType::Int(_)) {
            unsupported("non-numeric binary operands");
        }
        let lhs = self.convert_operand(
            &mut left.code,
            &left.value.ty,
            left.value.value,
            &ty,
            left.signed,
        );
        let rhs = self.convert_operand(
            &mut right.code,
            &right.value.ty,
            right.value.value,
            &ty,
            right.signed,
        );
        let target = self.allocate();
        let (instruction, result_ty) = if let Some(condition) = comparison(op, signed) {
            let instruction = if float {
                Instruction::FloatCompare {
                    target,
                    condition: float_comparison(op).unwrap(),
                    ty,
                    lhs,
                    rhs,
                }
            } else {
                Instruction::Compare {
                    target,
                    condition,
                    ty,
                    lhs,
                    rhs,
                }
            };
            (instruction, LlvmType::Int(1))
        } else {
            let operation = operation(op, float, left.signed);
            (
                Instruction::Operation {
                    target,
                    op: operation,
                    ty: ty.clone(),
                    lhs,
                    rhs,
                },
                ty,
            )
        };
        left.code.extend(right.code);
        self.emit_arithmetic(&mut left.code, instruction, left.signed);
        Lowered {
            signed: left.signed && result_ty != LlvmType::Int(1),
            value: LlvmValue {
                code: left.code,
                ty: result_ty,
                reg: Some(target),
                in_reg: true,
            },
        }
    }

    pub(super) fn emit_unary(&mut self, op: &AstOp, mut operand: Lowered) -> Lowered {
        if matches!(op, AstOp::AddressOf | AstOp::MutOf) {
            if *op == AstOp::MutOf && operand.value.in_reg {
                fail("Checked mutable borrow has no storage");
            }
            self.address(&mut operand.value);
            operand.value.ty = LlvmType::Ptr;
            operand.value.in_reg = true;
            operand.signed = false;
            return operand;
        }
        if *op == AstOp::BitPattern {
            let original = operand.value.ty.clone();
            let bits = match original {
                LlvmType::Float => Some(32),
                LlvmType::Double => Some(64),
                LlvmType::Int(_) => None,
                _ => fail("bit pattern requires a scalar"),
            };
            if let Some(bits) = bits {
                let value = self.load(&mut operand.value);
                let target = self.allocate();
                let ty = LlvmType::Int(bits);
                operand.value.code.push(Instruction::Cast {
                    target,
                    op: crate::instruction::Cast::Bitcast,
                    value: TypedValue {
                        ty: original,
                        value,
                    },
                    to: ty.clone(),
                });
                operand.value.ty = ty;
                operand.value.reg = Some(target);
                operand.value.in_reg = true;
            }
            operand.signed = false;
            return operand;
        }
        let rhs = self.load(&mut operand.value);
        let ty = operand.value.ty.clone();
        let float = matches!(ty, LlvmType::Float | LlvmType::Double);
        let target = self.allocate();
        let instruction = match op {
            AstOp::Negate if float => Instruction::Operation {
                target,
                op: IrOp::FSub,
                ty: ty.clone(),
                lhs: IrValue::Val("0x8000000000000000".into()),
                rhs,
            },
            AstOp::Negate if matches!(ty, LlvmType::Int(_)) => Instruction::Operation {
                target,
                op: IrOp::Sub,
                ty: ty.clone(),
                lhs: IrValue::Integer(0),
                rhs,
            },
            AstOp::BitNot if matches!(ty, LlvmType::Int(_)) => Instruction::Operation {
                target,
                op: IrOp::Xor,
                ty: ty.clone(),
                lhs: IrValue::Integer(-1),
                rhs,
            },
            AstOp::LogicalNot if ty == LlvmType::Int(1) => Instruction::Operation {
                target,
                op: IrOp::Xor,
                ty: ty.clone(),
                lhs: IrValue::Bool(true),
                rhs,
            },
            _ => {
                unsupported("unary operator");
            }
        };
        self.emit_arithmetic(&mut operand.value.code, instruction, operand.signed);
        operand.value.reg = Some(target);
        operand.value.in_reg = true;
        operand
    }
}

fn operation(op: &AstOp, float: bool, signed: bool) -> IrOp {
    use AstOp::*;
    match (op, float, signed) {
        (Add, true, _) => IrOp::FAdd,
        (Subtract, true, _) => IrOp::FSub,
        (Multiply, true, _) => IrOp::FMul,
        (Divide, true, _) => IrOp::FDiv,
        (Remainder, true, _) => IrOp::FRem,
        (Add, false, _) => IrOp::Add,
        (Subtract, false, _) => IrOp::Sub,
        (Multiply, false, _) => IrOp::Mul,
        (Divide, false, true) => IrOp::SDiv,
        (Divide, false, false) => IrOp::UDiv,
        (Remainder, false, true) => IrOp::SRem,
        (Remainder, false, false) => IrOp::URem,
        (BitAnd, false, _) => IrOp::And,
        (BitOr, false, _) => IrOp::Or,
        (BitXor, false, _) => IrOp::Xor,
        (ShiftLeft, false, _) => IrOp::Shl,
        (ShiftRight, false, true) => IrOp::AShr,
        (ShiftRight, false, false) => IrOp::LShr,
        _ => {
            unsupported("binary operator");
        }
    }
}

fn comparison(op: &AstOp, signed: bool) -> Option<Condition> {
    use AstOp::*;
    Some(match (op, signed) {
        (Equal, _) => Condition::Eq,
        (NotEqual, _) => Condition::Ne,
        (Less, true) => Condition::SLt,
        (LessOrEqual, true) => Condition::SLe,
        (Greater, true) => Condition::SGt,
        (GreaterOrEqual, true) => Condition::SGe,
        (Less, false) => Condition::ULt,
        (LessOrEqual, false) => Condition::ULe,
        (Greater, false) => Condition::UGt,
        (GreaterOrEqual, false) => Condition::UGe,
        _ => return None,
    })
}

fn float_comparison(op: &AstOp) -> Option<FloatCondition> {
    use AstOp::*;
    Some(match op {
        Equal => FloatCondition::OEq,
        NotEqual => FloatCondition::UNe,
        Less => FloatCondition::OLt,
        LessOrEqual => FloatCondition::OLe,
        Greater => FloatCondition::OGt,
        GreaterOrEqual => FloatCondition::OGe,
        _ => return None,
    })
}
