//! Symbol-dependent lookups for the GSIR verifier. Abstract control flow and
//! operand evaluation order live in mlc_gsir, independent of compiler tables.
use super::*;
use crate::diagnostic::error::{CompileError, IllegalUseError, ResolveError};
#[cfg(test)]
mod tests;

impl Context<'_> {
    fn payload(&mut self, owner: TypeIndex, ty: TypeIndex, span: Span) -> Ty {
        if !ty.is_generic(self.s) {
            return Some(ty);
        }
        let bindings = self.application_bindings(owner)?;
        super::substitute(self.c, ty, &bindings, self.s, &Default::default(), span)
    }
    // Abstract applications keep their candidates on the declaration.
    pub(super) fn union_declaration(&self, t: TypeIndex) -> Option<&crate::ast::types::UnionType> {
        self.initializer_unit(t)?.variant.as_ref()
    }
}

impl Host for Context<'_> {
    fn spread_marker(&self) -> TypeIndex {
        TypeIndex::empty()
    }
    fn constant_slot(&mut self, slot: usize) {
        self.constant_slots.insert(slot);
    }
    fn check_bare_return(&mut self, expected: TypeIndex, span: Span) {
        // A callable return projection can specialize to void. An ordinary
        // type parameter always denotes a value, even without a known layout.
        if expected.is_empty() {
            return;
        }
        if self
            .generic(expected)
            .and_then(|id| self.s.get_generic(id).projection.as_ref())
            .is_some_and(|p| p.allow_void)
        {
            return self.defer(DeferredReason::Projection, span);
        }
        self.c.submit_error(
            CompileError::IllegalUse(IllegalUseError::ReturnValueRequired),
            span,
        );
    }
    fn duplicate_variable(&mut self, name: &str, span: Span) {
        self.c.submit_error(
            CompileError::IllegalUse(IllegalUseError::DuplicateVariable { name: name.into() }),
            span,
        );
    }
    fn consumes_value(&self, t: TypeIndex) -> bool {
        !t.is_empty() && t.is_generic(self.s) && !self.copyable(t)
    }
    fn variable_type(&mut self, raw: &Spanned<TempType>) -> Ty {
        crate::ast::types::resolve_type_with_bindings(self.c, raw.clone(), self.s, &self.types)
    }
    fn enum_label(&mut self, path: &TempPath) -> Option<usize> {
        self.s
            .enum_value(self.c, path)
            .ok()
            .map(|label| label.value)
    }
    fn missing_enum_label(&self, t: TypeIndex, labels: &[usize]) -> bool {
        let CompileType::Enum(e) = self.s.get_type(t).unqualified(self.s) else {
            return false;
        };
        e.values.iter().any(|v| {
            !labels
                .iter()
                .any(|&i| e.values.get(i).is_some_and(|p| p.matches_pattern(v)))
        })
    }
    fn variant_count(&self, t: TypeIndex) -> Option<usize> {
        self.union_declaration(t).map(|u| u.candidates.len())
    }
    fn propagation_success(&mut self, t: TypeIndex, returns: Ty, span: Span) -> Ty {
        let owner = t.unqualified_index(self.s);
        let target = returns
            .filter(|t| !t.is_empty())
            .map(|t| t.unqualified_index(self.s));
        if target.is_none() && !self.deferred_return {
            self.error(
                span,
                "`?` requires an enclosing function with a return value",
            );
        }
        if matches!(self.s.get_type(owner),CompileType::Enum(e) if e.propagate) {
            if target.is_some_and(|t| t != owner && self.generic(t).is_none()) {
                self.error(span, "`?` requires the same enum as the return type");
            }
            return Some(owner);
        }
        let Some(variant) = self.union_declaration(owner).filter(|v| v.propagate) else {
            if self.generic(owner).is_none() {
                self.error(
                    span,
                    "`?` requires a union or enum declared with `= Success ? Failure`",
                );
            }
            return None;
        };
        let &[ok, err] = variant.candidates.as_slice() else {
            return None;
        };
        let success = self.payload(owner, ok, span);
        let Some(target) = target.filter(|&t| t != owner && self.generic(t).is_none()) else {
            return success;
        };
        let Some(&[_, failure]) = self
            .union_declaration(target)
            .filter(|v| v.propagate)
            .map(|v| v.candidates.as_slice())
        else {
            self.error(span, "`?` requires a propagation union as the return type");
            return success;
        };
        if let (Some(a), Some(b)) = (
            self.payload(owner, err, span),
            self.payload(target, failure, span),
        ) {
            if !a.is_generic(self.s) && !b.is_generic(self.s) {
                if !mlc_expression::control::same_failure(a, b, self.s) {
                    self.error(
                        span,
                        format!(
                            "Failure type `{}` must exactly match `{}`",
                            self.display(a),
                            self.display(b)
                        ),
                    );
                }
            } else {
                self.compatible(Some(b), Some(a), span);
            }
        }
        success
    }
    fn literal(&mut self, kind: &TempLiteralKind, text: &str, expected: Ty) -> Ty {
        match kind {
            TempLiteralKind::Integer => Some(self.s.get_base(DataType::Integer, 32, true)),
            TempLiteralKind::Float => Some(self.s.get_base(DataType::Float, 64, true)),
            TempLiteralKind::Boolean => Some(self.bool_type()),
            TempLiteralKind::String => {
                if let Some(target) = expected.filter(|&t| matches!(self.shape(t), Shape::List(_)))
                    && let Some(value) = mlc_syntax::string_literal::decode(text)
                    && mlc_expression::ast::linear::build::accepts_string_literal(
                        target, &value, self.s,
                    )
                {
                    return Some(target);
                }
                self.s.named_type(self.c, "str")
            }
            TempLiteralKind::Null => None,
        }
    }
    fn field_on(&mut self, owner: TypeIndex, name: &str, receiver: bool, span: Span) -> Ty {
        self.field_on(owner, name, receiver, span)
    }
    fn consuming(&self, owner: TypeIndex, name: &str) -> bool {
        self.consuming(owner, name)
    }
    fn method(&mut self, owner: TypeIndex, name: &str, args: &[Ty], span: Span) -> Ty {
        self.method(owner, name, args, span)
    }
    fn infix(&mut self, values: Vec<(Ty, Span)>, operators: &[Operator]) -> Ty {
        mlc_expression::overload::infix(values, operators, &mut |(left, _), op, (right, _), at| {
            Ok::<_, std::convert::Infallible>(left.and_then(|t| self.operator(t, op, &[right], at)))
        })
        .unwrap()
    }
    fn operator(&mut self, owner: TypeIndex, op: &Operator, args: &[Ty], span: Span) -> Ty {
        self.operator(owner, op, args, span)
    }
    fn path(&mut self, path: &TempPath, span: Span) -> Ty {
        self.path(path, span)
    }
    fn function_address(&mut self, path: &TempPath, span: Span) -> Ty {
        use crate::ast::symbols::PathSymbol;
        match self.s.resolve_path(self.c, path, None) {
            Some(PathSymbol::Function { index, generic }) => {
                let f = self.s.get_function(index, generic);
                if f.constant {
                    self.error(span, "cannot take the address of a const function");
                } else if f.builtin().is_some() {
                    self.c.submit_error(
                        CompileError::IllegalUse(IllegalUseError::UnsupportedSymbolValue),
                        span,
                    );
                } else if !generic {
                    return Some(mlc_expression::ast::linear::build::address_type(
                        index, self.s,
                    ));
                }
            }
            Some(_) => {
                self.c.submit_error(
                    CompileError::IllegalUse(IllegalUseError::SymbolNotCallable),
                    span,
                );
            }
            None => {
                self.c
                    .submit_error(CompileError::Resolve(ResolveError::UnknownFunction), span);
            }
        }
        None
    }
    type CallPlan = super::calls::CallPlan;
    fn plan_call(
        &mut self,
        callee: &mlc_gsir::Callee,
        owner: Ty,
        receiver: bool,
        count: usize,
        expected: Ty,
        span: Span,
    ) -> Option<Self::CallPlan> {
        self.plan_call(callee, owner, receiver, count, expected, span)
    }
    fn argument_targets(&mut self, plan: &Self::CallPlan, span: Span) -> Vec<Ty> {
        self.argument_targets(plan, span)
    }
    fn finish_call(
        &mut self,
        plan: Self::CallPlan,
        args: &[mlc_gsir::Operand],
        actual: &[Ty],
        span: Span,
    ) -> Ty {
        self.finish_call(plan, args, actual, span)
    }
}
