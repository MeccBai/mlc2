use super::*;
use crate::ast::builtins::Builtin;
use crate::instruction::{Cast, Operator};
use mlc_semantic::ast::linear::Intrinsic;

mod allocation;
mod concurrency;
mod termination;
mod text;

impl Expander<'_> {
    pub(super) fn emit_intrinsic(
        &mut self,
        op: Intrinsic,
        mut args: impl Iterator<Item = Lowered>,
    ) -> Lowered {
        if matches!(op, Intrinsic::Atomic { .. }) {
            return self.concurrency(op, args);
        }
        if let Intrinsic::Create {
            element_type,
            aggregate,
        } = op
        {
            return self.emit_create(element_type, aggregate, args);
        }
        let first = args.next().unwrap();
        match op {
            Intrinsic::Atomic { .. } | Intrinsic::Create { .. } => unreachable!(),
            Intrinsic::Alloc {
                element_type,
                null_init,
                raw,
            } => self.emit_alloc(element_type, null_init, raw, first),
            Intrinsic::Dealloc { resource_type, raw } => {
                self.emit_dealloc(resource_type, raw, first.value)
            }
            Intrinsic::Cast { target } => self.emit_numeric_cast(target, first),
            Intrinsic::Address { .. } => self.emit_address(first),
            Intrinsic::Abort => self.terminate(Builtin::Abort, None, first.value),
            Intrinsic::RejectCheck => self.ctfe_output(3, first.value),
            Intrinsic::Panic => self.terminate(
                Builtin::Panic,
                Some(first.value),
                args.next().unwrap().value,
            ),
            Intrinsic::StrFirstByte => self.str_first_byte(first.value),
            Intrinsic::StrLen => self.str_field(Builtin::StrLen, first.value),
            Intrinsic::StrPtr => self.str_field(Builtin::StrAsPtr, first.value),
            Intrinsic::StrEq | Intrinsic::StrAt | Intrinsic::StrView => {
                self.str_operation(op, std::iter::once(first).chain(args))
            }
            Intrinsic::StrFromParts => {
                let length = args.next().unwrap();
                self.str_from_parts(first.value, length.value, length.signed)
            }
        }
    }

    pub(super) fn emit_value_builtin(
        &mut self,
        kind: Builtin,
        mut values: impl Iterator<Item = Lowered>,
    ) -> Lowered {
        let first = values.next().unwrap().value;
        match kind {
            Builtin::Abort => self.terminate(kind, None, first),
            Builtin::Panic => self.terminate(kind, Some(first), values.next().unwrap().value),
            Builtin::CtfePrint | Builtin::CtfePrintln | Builtin::CtfeError => self.ctfe_output(
                match kind {
                    Builtin::CtfePrint => 0,
                    Builtin::CtfePrintln => 1,
                    Builtin::CtfeError => 2,
                    _ => unreachable!(),
                },
                first,
            ),
            Builtin::StrFirstByte => self.str_first_byte(first),
            Builtin::StrFromParts => {
                let length = values.next().unwrap();
                self.str_from_parts(first, length.value, length.signed)
            }
            Builtin::ConstCStr | Builtin::StrAsPtr | Builtin::StrLen => self.str_field(kind, first),
            _ => unreachable!("builtin requires specialized lowering"),
        }
    }

    pub(super) fn emit_address(&mut self, mut input: Lowered) -> Lowered {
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

    pub(super) fn emit_numeric_cast(&mut self, result: TypeIndex, mut input: Lowered) -> Lowered {
        let operand = self.load(&mut input.value);
        let ty = IrGenerator::type_lowering(result, self.symbols);
        let signed = self.signed(result);
        let op = match (&input.value.ty, &ty) {
            (a, b) if a == b => None,
            (LlvmType::Ptr, LlvmType::Int(_)) => Some(Cast::PtrToInt),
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

    pub(super) fn emit_wide_integer(&mut self, integer: i128, width: u32) -> Lowered {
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
    }
}
