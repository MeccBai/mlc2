//! Definition-time numeric assignments use the same conversion rules as ELIR.
//! Never evaluate a generic expression just to decide whether it can narrow.
use super::*;
use crate::ast::operand::{self, ConstValue};
use crate::diagnostic::error::CompileError;
use crate::infer::numeric::{initialize_literal, is_numeric, narrows_float, runtime_conversion};
use mlc_gsir::{Callee, Expr, Operand};
use mlc_type::scalar::Number;

fn ungroup(mut value: &Operand) -> &Expr {
    while let Expr::Group(inner) = &value.0 {
        value = inner;
    }
    &value.0
}

fn cast_input(expr: &Expr) -> Option<&Operand> {
    if let Expr::Call {
        callee: Callee::GenericPath { path, .. },
        args,
    } = expr
        && let [input] = args.as_slice()
        && mlc_builtin::call_definition(&path.segments, false, None)?.kind
            == mlc_builtin::Builtin::Cast
    {
        return Some(input);
    }
    None
}

impl Context<'_> {
    fn numeric_literal(&self, value: &Operand) -> Option<ConstValue> {
        let (expr, negative) = match ungroup(value) {
            Expr::Unary {
                op: Operator::Negate,
                value,
            } => (ungroup(value), true),
            expr => (expr, false),
        };
        let Expr::Literal {
            kind: kind @ (TempLiteralKind::Integer | TempLiteralKind::Float),
            text,
        } = expr
        else {
            return None;
        };
        let text = if negative {
            format!("-{text}")
        } else {
            text.clone()
        };
        Some(operand::literal((*kind, text), self.s))
    }

    pub(super) fn assigned_literal(
        &self,
        value: &Operand,
        actual: TypeIndex,
    ) -> Option<ConstValue> {
        // Apply an explicit cast before testing the implicit conversion. In
        // particular cast<u8>(-1) denotes 255, not the original literal.
        if let Some(input) = cast_input(ungroup(value)) {
            let literal = self.numeric_literal(input)?;
            let (Shape::Base(from), Shape::Base(to)) = (self.shape(literal.ty), self.shape(actual))
            else {
                return None;
            };
            let value = Number::parse(&literal.value, from)?.cast(to)?;
            Some(ConstValue { value, ty: actual })
        } else {
            self.numeric_literal(value)
        }
    }

    pub(super) fn runtime_operand(&self, value: &Operand) -> bool {
        match ungroup(value) {
            Expr::Read(slot) => !self.constant_slots.contains(slot),
            Expr::Member { base, .. } => self.runtime_operand(base),
            Expr::Unary { value, .. } => self.runtime_operand(value),
            Expr::Binary { operands, .. } => operands.iter().any(|v| self.runtime_operand(v)),
            call @ Expr::Call { .. } => cast_input(call).is_some_and(|v| self.runtime_operand(v)),
            _ => false,
        }
    }

    pub(super) fn check_numeric(&mut self, expected: Ty, actual: Ty, value: &Operand) -> bool {
        let (Some(target), Some(actual)) = (expected, actual) else {
            return false;
        };
        if !is_numeric(target, self.s) || !is_numeric(actual, self.s) {
            return false;
        }
        let result = if let Some(literal) = self.assigned_literal(value, actual) {
            initialize_literal(&literal, actual, target, self.s).map(|_| ())
        } else {
            let conversion = runtime_conversion(actual, target, self.s);
            // Only a failed conversion needs the constant-value exception.
            if conversion.is_err()
                && !self.runtime_operand(value)
                && !narrows_float(actual, target, self.s)
            {
                self.defer(DeferredReason::ConstantValue, value.1);
                return true;
            }
            conversion.map(|_| ())
        };
        if let Err(error) = result {
            self.c
                .submit_error(CompileError::IllegalUse(error), value.1);
        }
        true
    }
}
