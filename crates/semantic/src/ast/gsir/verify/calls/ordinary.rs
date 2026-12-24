//! Check resolved builtin operands without manufacturing ELIR or evaluating
//! expressions in the defining module.
use super::*;
use mlc_builtin::{Builtin, BuiltinDefinition, invoke};
use mlc_expression::ast::linear::build::BuiltinPlanner;
use mlc_gsir::Operand;

impl Context<'_> {
    pub(super) fn check_ordinary<'a>(
        &mut self,
        def: &'static BuiltinDefinition,
        explicit: &[Ty],
        operand: impl Fn(usize) -> Option<&'a Operand>,
        actual: &[Ty],
        span: Span,
    ) -> Ty {
        let target = match explicit.first() {
            Some(t) => Some(t.filter(|ty| !ty.is_empty())?),
            None => None,
        };
        // Keep independent result facts even when operand validation needs
        // specialization. Known get_addr arguments still go through the planner.
        let uintptr = || {
            self.s.get_base(
                DataType::Integer,
                self.c.target_layout().ptr_size * 8,
                false,
            )
        };
        match def.kind {
            Builtin::Abort => return None,
            Builtin::IsDebug => return Some(self.bool_type()),
            Builtin::Size => return Some(uintptr()),
            Builtin::GetAddr
                if actual[0].is_none_or(|t| t.is_empty() || self.generic(t).is_some()) =>
            {
                let result = uintptr();
                self.defer(
                    if actual[0].is_none() {
                        DeferredReason::OperandType
                    } else {
                        DeferredReason::Specialization
                    },
                    span,
                );
                return Some(result);
            }
            Builtin::SourceLocation => return self.s.local_type("str"),
            Builtin::Todo => return Some(self.s.get_base(DataType::Integer, 32, true)),
            _ => {}
        }
        let types = actual.iter().copied().flatten().filter(|t| !t.is_empty());
        if types.clone().count() != actual.len() {
            self.defer(DeferredReason::OperandType, span);
        } else if types.clone().any(|t| self.generic(t).is_some())
            || target.is_some_and(|t| self.generic(t).is_some())
        {
            // A result type may already be available (e.g. cast), even if
            // operand legality still depends on the concrete representation.
            self.defer(DeferredReason::Specialization, span);
        }
        if def.kind.bit_operator().is_some() {
            // Even with an opaque sibling, a known operand must be a base
            // scalar. Result representation follows the last operand.
            let known = types.clone().filter(|&t| self.generic(t).is_none());
            known.clone().next()?;
            if !invoke::bit_arguments(known.map(
                |ty| match self.s.get_type(ty).unqualified(self.s) {
                    CompileType::Base(base) => Some(base),
                    _ => None,
                },
            )) {
                self.c.submit_error(
                    CompileError::IllegalUse(IllegalUseError::InvalidBuiltinArgument {
                        name: def.name.into(),
                    }),
                    span,
                );
                return None;
            }
            let last = actual
                .last()?
                .filter(|t| !t.is_empty() && self.generic(*t).is_none())?;
            return Some(crate::infer::operator_type(&Operator::BitPattern, last, self.s).ty);
        }
        if types.clone().count() != actual.len() {
            return None;
        }
        // Keep the shape of open applications. Inferred creation also
        // produces $mut T for every valid T, even before T is concrete.
        if types.clone().any(|t| self.generic(t).is_some()) {
            match def.kind {
                Builtin::UnsafeCreate if target.is_none() || target == actual[0] => {}
                Builtin::Cast => return target,
                _ => return None,
            }
        }
        if target.is_some_and(|t| self.generic(t).is_some()) {
            match def.kind {
                Builtin::Cast => return target,
                Builtin::UnsafeCreate if actual[0] != target => return None,
                _ => {}
            }
        }
        if matches!(def.kind, Builtin::StrFromParts | Builtin::StrMutFromParts)
            && actual[0].is_some_and(|t| t.is_generic(self.s))
        {
            return None;
        }
        let first = operand(0)?;
        let count = if matches!(def.kind, Builtin::Alloc | Builtin::NullAlloc) {
            self.assigned_literal(first, actual[0]?)
                .and_then(|literal| literal.value.parse().ok())
                .map(|n| (n, first.1))
        } else {
            None
        };
        // A named constant or folded expression can be represented by a
        // narrower integer. Only lowering knows its final constant status.
        let maybe_constant = !self.runtime_operand(first);
        let plan = BuiltinPlanner {
            config: self.c,
            symbols: self.s,
            count,
        }
        .plan(def, target, types, maybe_constant, span)
        .ok()?;
        for (i, (&source, required)) in actual.iter().zip(plan.targets).enumerate() {
            let arg = operand(i)?;
            let (Some(source), Some(required)) = (source, required) else {
                continue;
            };
            if source.is_generic(self.s) || required.is_generic(self.s) {
                self.compatible(Some(required), Some(source), arg.1);
                continue;
            }
            if !self.check_numeric(Some(required), Some(source), arg)
                && let Err(error) =
                    crate::infer::numeric::runtime_conversion(source, required, self.s)
            {
                self.c.submit_error(CompileError::IllegalUse(error), arg.1);
            }
        }
        plan.result_type
    }
}
