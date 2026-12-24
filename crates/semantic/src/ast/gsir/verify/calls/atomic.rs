//! Validate the same receiver, storage and order rules as concrete calls.
//! A symbolic storage field still determines the value and result types.
use super::*;
use mlc_builtin::{
    AtomicOp, Builtin, BuiltinDefinition, Order,
    invoke::atomic::{self as rules, Error},
};
use mlc_core::{CompilerTypes, constant::ConstantData};
use mlc_expression::builtin::atomic_error;
use mlc_gsir::{Expr, Operand};

impl Context<'_> {
    fn atomic_storage(&mut self, source: TypeIndex, span: Span) -> Result<Ty, Error> {
        if self.generic(source).is_some() {
            return Ok(None);
        }
        let owner = rules::receiver::<CompilerTypes>(source, self.s)?;
        if self.generic(owner).is_some() {
            return Ok(None);
        }
        let unit = self.initializer_unit(owner).ok_or(Error::InvalidReceiver)?;
        let field = rules::member::<CompilerTypes>(unit)?;
        let Some(fields) = self.projected_members(owner, vec![field], span) else {
            return Ok(None);
        };
        let ty = fields[0];
        if self.generic(ty).is_none() {
            rules::layout::<CompilerTypes>(ty, self.s)?;
        }
        Ok(Some(ty))
    }

    fn atomic_order(&mut self, expected: TypeIndex, arg: &Operand, ty: Ty) -> Option<Order> {
        let ty = ty.filter(|t| !t.is_empty())?;
        if self.generic(ty).is_some() {
            return None;
        }
        if self.s.get_type(ty).unqualified(self.s) != self.s.get_type(expected).unqualified(self.s)
        {
            self.c.submit_error(
                CompileError::IllegalUse(IllegalUseError::AtomicOrderConstant),
                arg.1,
            );
            return None;
        }
        // A const generic's value is only available at specialization.
        let mut expr = &arg.0;
        while let Expr::Group(inner) = expr {
            expr = &inner.0;
        }
        let Expr::Path(path) = expr else { return None };
        let constant = match self.s.resolve_path(self.c, path, None)? {
            PathSymbol::EnumValue(_) => resolver::enum_constant(self.c, path, self.s, arg.1)?.1,
            PathSymbol::Variable(v) => v.constant_value()?.clone(),
            _ => return None,
        };
        let ConstantData::Scalar(value) = constant else {
            return None;
        };
        rules::order(&value.value)
    }

    pub(super) fn check_atomic<'a>(
        &mut self,
        def: &'static BuiltinDefinition,
        order_type: TypeIndex,
        operand: impl Fn(usize) -> Option<&'a Operand>,
        actual: &[Ty],
        span: Span,
    ) -> Ty {
        let Builtin::Atomic(op) = def.kind else {
            unreachable!()
        };
        debug_assert_eq!(actual.len(), def.arguments);
        let last = actual.len() - 1;
        let order = operand(last).and_then(|arg| self.atomic_order(order_type, arg, actual[last]));
        let compare = op == AtomicOp::CompareExchange;
        let success = if compare {
            operand(last - 1).and_then(|arg| self.atomic_order(order_type, arg, actual[last - 1]))
        } else {
            None
        };
        if order.is_none() || (compare && success.is_none()) {
            self.defer(DeferredReason::ConstantValue, span);
        }
        // SeqCst admits every legal failure order. With an unknown success
        // order this rejects only failures which no specialization can use.
        if let Some(order) = order
            && let Err(error) =
                rules::instruction(op, order, success.or(compare.then_some(Order::SeqCst)))
        {
            self.c.submit_error(
                CompileError::IllegalUse(atomic_error(def, error)),
                operand(last)?.1,
            );
        }
        let receiver = actual[0].filter(|t| !t.is_empty())?;
        let ty = match self.atomic_storage(receiver, span) {
            Ok(Some(ty)) => ty,
            Ok(None) => {
                self.defer(DeferredReason::Specialization, span);
                return None;
            }
            Err(error) => {
                self.c.submit_error(
                    CompileError::IllegalUse(atomic_error(def, error)),
                    operand(0)?.1,
                );
                return None;
            }
        };
        for i in 1..last - usize::from(compare) {
            if let Some(arg) = operand(i) {
                self.compatible(Some(ty), actual[i], arg.1);
            }
        }
        (op != AtomicOp::Store).then_some(ty)
    }
}
