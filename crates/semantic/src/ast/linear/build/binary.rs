//! Concrete type and diagnostic operations for expression arithmetic.
use super::*;
use crate::ast::{linear::CompilerModel, types::CompilerTypes};
use crate::constant_eval::check_integer_range;
use mlc_expression::binary::{Binary, Host, Invalid};

pub(super) fn resolve_binary(
    config: &mut Config,
    operands: Vec<Spanned<TempExpr>>,
    operators: Vec<Operator>,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
    compound_target: Option<TypeIndex>,
) -> Result<ResolvedOperand, EirError> {
    Binary {
        config,
        host: &mut Scope { symbols, context },
    }
    .resolve(operands, operators, span, compound_target)
}

pub(super) fn resolve_native(
    config: &mut Config,
    operands: Vec<(ResolvedOperand, Span)>,
    operators: Vec<Operator>,
    span: Span,
    symbols: &mut dyn Resolution,
    compound_target: Option<TypeIndex>,
) -> Result<ResolvedOperand, EirError> {
    Binary {
        config,
        host: &mut Scope {
            symbols,
            context: None,
        },
    }
    .native(operands, operators, span, compound_target)
}

pub(super) fn compound_rhs(
    config: &mut Config,
    value: Spanned<TempExpr>,
    target: TypeIndex,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<ResolvedOperand, EirError> {
    Binary {
        config,
        host: &mut Scope { symbols, context },
    }
    .compound_rhs(value, target)
}

struct Scope<'a> {
    symbols: &'a mut dyn Resolution,
    context: Option<&'a dyn StatementView>,
}

impl Host<CompilerModel, CompilerTypes> for Scope<'_> {
    fn symbols(&self) -> &(dyn SymbolLookup + '_) {
        self.symbols
    }
    fn resolve(
        &mut self,
        config: &mut Config,
        expr: Spanned<TempExpr>,
    ) -> Result<ResolvedOperand, EirError> {
        resolve(config, expr, self.symbols, self.context)
    }
    fn infix(
        &mut self,
        config: &mut Config,
        operands: Vec<(ResolvedOperand, Span)>,
        operators: &[Operator],
    ) -> Result<ResolvedOperand, EirError> {
        overload::infix(config, operands, operators, self.symbols, self.context)
    }
    fn qualify(&mut self, ty: TypeIndex, immutable: bool) -> TypeIndex {
        ty.with_immutability(immutable, self.symbols)
    }
    fn prepare(
        &self,
        config: &mut Config,
        value: ResolvedOperand,
        target: TypeIndex,
        span: Span,
    ) -> Result<ResolvedOperand, EirError> {
        let (input, constant) = prepare(config, value, target, span, self.symbols)?;
        let mut value = ResolvedOperand::value(input.source, target);
        value.constant = constant;
        Ok(value)
    }
    fn invalid(&self, config: &mut Config, kind: Invalid<TypeIndex>, span: Span) {
        let error = match kind {
            Invalid::Unknown => IllegalUseError::CannotInferType,
            Invalid::Function => IllegalUseError::InvalidFunctionPointerOperation,
            Invalid::String => IllegalUseError::InvalidStringOperation,
            Invalid::Mismatch { target, actual } => IllegalUseError::TypeMismatched {
                expected: target.format(self.symbols),
                found: if actual.is_empty() {
                    "void".into()
                } else {
                    actual.format(self.symbols)
                },
            },
        };
        config.submit_error(CompileError::IllegalUse(error), span);
    }
    fn check_range(
        &self,
        config: &mut Config,
        value: i128,
        target: TypeIndex,
        span: Span,
    ) -> Result<(), EirError> {
        check_integer_range(value, target, config, self.symbols, span)
            .then_some(())
            .ok_or(EirError { span })
    }
    fn lower(
        &self,
        config: &mut Config,
        sources: Vec<OperandSource>,
        types: Vec<(TypeIndex, Span)>,
        operators: Vec<Operator>,
        ty: TypeIndex,
        span: Span,
    ) -> OperandSource {
        let source = control::ordered_binary(config, sources, types, operators, ty, span);
        crate::ast::semantic::value(config, self.symbols, span, ty, "variable", None);
        source
    }
}
