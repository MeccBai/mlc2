use super::*;
use crate::ast::{builtins::Builtin, function::FuncSymbol};
use crate::instruction::{Cast, Operator};

mod allocation;
mod termination;
mod text;

impl Expander<'_> {
    pub(super) fn builtin(
        &mut self,
        kind: Builtin,
        symbol: &FuncSymbol,
        arguments: &[Expression],
    ) -> Lowered {
        match kind {
            Builtin::Abort | Builtin::Panic => self.terminate(kind, arguments),
            Builtin::CtfePrint | Builtin::CtfePrintln => self.ctfe_output(kind, &arguments[0]),
            Builtin::Dealloc => self.dealloc(symbol, &arguments[0]),
            Builtin::StrFirstByte => self.str_first_byte(&arguments[0]),
            Builtin::StrFromParts => self.str_from_parts(symbol, arguments),
            Builtin::ConstCStr | Builtin::StrAsPtr | Builtin::StrLen => {
                self.str_field(kind, &arguments[0])
            }
            Builtin::Address => self.address_cast(symbol, &arguments[0]),
            Builtin::Cast => self.numeric_cast(symbol, &arguments[0]),
            Builtin::Alloc | Builtin::ZeroAlloc => self.alloc(kind, symbol, &arguments[0]),
            Builtin::IsDebug
            | Builtin::HostOs
            | Builtin::SourceLocation
            | Builtin::Todo
            | Builtin::Size
            | Builtin::BitAnd
            | Builtin::BitXor
            | Builtin::BitOr
            | Builtin::BitNot
            | Builtin::BitShl
            | Builtin::BitShr => unreachable!(),
        }
    }

    fn address_cast(&mut self, symbol: &FuncSymbol, argument: &Expression) -> Lowered {
        let mut input = self.expression_expected(argument, Some(symbol.params[0].0));
        let operand = self.load(&mut input.value);
        let target = self.allocate();
        input.value.code.push(Instruction::Cast {
            target,
            op: Cast::IntToPtr,
            value: TypedValue {
                ty: input.value.ty,
                value: operand,
            },
            to: LlvmType::Ptr,
        });
        input.value.ty = LlvmType::Ptr;
        input.value.reg = Some(target);
        input.value.in_reg = true;
        input.signed = false;
        input
    }

    fn numeric_cast(&mut self, symbol: &FuncSymbol, argument: &Expression) -> Lowered {
        let mut input = self.integer_input(argument, 128);
        let operand = self.load(&mut input.value);
        let result = symbol
            .ret_type
            .unwrap_or_else(|| fail("Missing cast target"));
        let ty = IrGenerator::type_lowering(result, self.symbols);
        let signed = self.signed(result);
        let op = match (&input.value.ty, &ty) {
            (a, b) if a == b => None,
            (LlvmType::Int(a), LlvmType::Int(b)) if a > b => Some(Cast::Trunc),
            (LlvmType::Int(_), LlvmType::Int(_)) => {
                Some(if input.signed { Cast::SExt } else { Cast::ZExt })
            }
            (LlvmType::Int(_), LlvmType::Float | LlvmType::Double) => Some(if input.signed {
                Cast::SIToFP
            } else {
                Cast::UIToFP
            }),
            (LlvmType::Float | LlvmType::Double, LlvmType::Int(_)) => {
                Some(if signed { Cast::FPToSI } else { Cast::FPToUI })
            }
            (LlvmType::Float, LlvmType::Double) => Some(Cast::FPExt),
            (LlvmType::Double, LlvmType::Float) => Some(Cast::FPTrunc),
            _ => fail("Checked cast has incompatible lowering types"),
        };
        if let Some(op) = op {
            let target = self.allocate();
            input.value.code.push(Instruction::Cast {
                target,
                op,
                value: TypedValue {
                    ty: input.value.ty.clone(),
                    value: operand,
                },
                to: ty.clone(),
            });
            input.value.reg = Some(target);
        }
        input.value.ty = ty;
        input.value.in_reg = true;
        input.signed = signed;
        input
    }

    fn integer_input(&mut self, argument: &Expression, width: u32) -> Lowered {
        // Keep wide integer literals intact before converting to the target type.
        if let Expression::ConstValueE(value, ..) = argument
            && let Ok(integer) = value.value.parse::<i128>()
            && value.ty.is_integer(self.symbols)
            && (integer < i32::MIN as i128 || integer > i32::MAX as i128)
        {
            let target = self.allocate();
            Lowered {
                value: LlvmValue {
                    code: vec![Instruction::Operation {
                        target,
                        op: Operator::Add,
                        ty: LlvmType::Int(width),
                        lhs: IrValue::Integer(0),
                        rhs: IrValue::Integer(integer),
                    }],
                    ty: LlvmType::Int(width),
                    reg: Some(target),
                    in_reg: true,
                },
                signed: integer < 0,
            }
        } else {
            self.expression(argument)
        }
    }
}
