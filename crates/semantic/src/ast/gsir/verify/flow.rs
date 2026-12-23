//! Symbol-dependent lookups for the GSIR verifier. Abstract control flow and
//! operand evaluation order live in mlc_gsir, independent of compiler tables.
use super::*;
use crate::diagnostic::error::{CompileError, IllegalUseError, ResolveError};
#[cfg(test)]
mod tests;

impl Context<'_> {
    // Abstract applications keep their candidates on the declaration.
    fn union_declaration(&self, t: TypeIndex) -> Option<&crate::ast::types::UnionType> {
        let CompileType::Unit(unit) = self.s.get_type(t).unqualified(self.s) else {
            return None;
        };
        unit.application
            .as_ref()
            .filter(|a| !a.concrete)
            .map_or(unit, |a| self.s.get_generic_unit(a.template))
            .variant
            .as_ref()
    }
}

impl Host for Context<'_> {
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
    fn propagation_success(&mut self, t: TypeIndex, span: Span) -> Ty {
        let owner = t.unqualified_index(self.s);
        if matches!(self.s.get_type(owner), CompileType::Enum(e) if e.propagate) {
            return Some(owner);
        }
        // Resolve only the success payload. Failure compatibility and control
        // flow are checked when lowering the specialized body.
        let variant = self.union_declaration(owner).filter(|v| v.propagate)?;
        let [success, _] = variant.candidates.as_slice() else {
            return None;
        };
        let success = *success;
        if !success.is_generic(self.s) {
            return Some(success);
        }
        let bindings = self.application_bindings(owner)?;
        super::substitute(
            self.c,
            success,
            &bindings,
            self.s,
            &Default::default(),
            span,
        )
    }
    fn literal(&mut self, kind: &TempLiteralKind) -> Ty {
        match kind {
            TempLiteralKind::Integer => Some(self.s.get_base(DataType::Integer, 32, true)),
            TempLiteralKind::Float => Some(self.s.get_base(DataType::Float, 64, true)),
            TempLiteralKind::Boolean => Some(self.bool_type()),
            TempLiteralKind::String => self.s.named_type(self.c, "str"),
            TempLiteralKind::Null => None,
        }
    }
    fn field(&mut self, owner: TypeIndex, name: &str, span: Span) -> Ty {
        self.field(owner, name, span)
    }
    fn consuming(&self, owner: TypeIndex, name: &str) -> bool {
        self.consuming(owner, name)
    }
    fn method(&mut self, owner: TypeIndex, name: &str, args: &[Ty], span: Span) -> Ty {
        self.method(owner, name, args, span)
    }
    fn operator(&mut self, owner: TypeIndex, op: &Operator, args: &[Ty], span: Span) -> Ty {
        self.operator(owner, op, args, span)
    }
    fn path(&mut self, path: &TempPath, span: Span) -> Ty {
        self.path(path, span)
    }
    fn function_address(&mut self, path: &TempPath, span: Span) {
        if self.s.resolve_path(self.c, path, None).is_none() {
            self.c
                .submit_error(CompileError::Resolve(ResolveError::UnknownFunction), span);
        }
    }
    fn named_call(
        &mut self,
        path: &TempPath,
        explicit: Option<&[Spanned<TempType>]>,
        partial: bool,
        args: &[Ty],
        span: Span,
    ) -> Ty {
        self.named_call(path, explicit, partial, args, span)
    }
    fn associated_call(&mut self, owner: &TempType, name: &str, args: &[Ty], span: Span) -> Ty {
        self.associated_call(owner, name, args, span)
    }
    fn indirect_call(&mut self, ty: Ty, actual: &[Ty], span: Span) -> Ty {
        self.indirect_call(ty, actual, span)
    }
}
