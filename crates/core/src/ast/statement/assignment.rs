use super::Statement;
use crate::ast::{
    config::Config,
    expression::Expression,
    symbols::{Resolution, StatementContext},
    types,
};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::{Spanned, TempExpr};

impl Statement {
    pub(super) fn create_assignment(
        config: &mut Config,
        target: Spanned<TempExpr>,
        value: Spanned<TempExpr>,
        symbols: &mut dyn Resolution,
        ctxt: Option<&StatementContext>,
        span: crate::lexer::Span,
        compound: bool,
    ) -> Self {
        let right_expr = Expression::new(config, value, symbols, ctxt);
        if right_expr.is_poisoned() {
            return Self::Poison;
        }
        let left_expr = Expression::new(config, target, symbols, ctxt);
        if left_expr.is_poisoned() {
            return Self::Poison;
        }
        let crate::infer::Inference::Value(crate::infer::Inferred {
            ty: target_type,
            category: crate::infer::ValueCategory::Place { mutable: true },
        }) = crate::TypeInfer::new(config, symbols).infer(&left_expr)
        else {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::InvalidAssignment),
                span,
            );
            return Self::Poison;
        };
        let source_type = right_expr.type_inference(config, symbols);
        let checked_type = [target_type, source_type].iter().any(|ty| {
            !ty.is_empty()
                && matches!(
                    symbols.get_type(*ty).unqualified(),
                    types::CompileType::Function(_) | types::CompileType::Str
                )
        });
        right_expr.check_constant_range(target_type, config, symbols, span);
        if config.is_poisoned() {
            return Self::Poison;
        }
        let mut infer = crate::TypeInfer::new(config, symbols);
        let compatible = infer
            .numeric_compatible_with_type(&right_expr, source_type, target_type)
            .unwrap_or_else(|| {
                !checked_type || infer.compatible_with_type(&right_expr, source_type, target_type)
            });
        if !compatible {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::TypeMismatched {
                    expected: target_type.format(symbols),
                    found: source_type.format(symbols),
                }),
                span,
            );
            return Self::Poison;
        }
        let mut value = right_expr.normalize_initializer(target_type, symbols);
        if compound && !super::compound::normalize(&mut value, target_type, config, symbols, span) {
            return Self::Poison;
        }
        let variable = match crate::ast::linear::build::checked(&left_expr, symbols, None) {
            Ok(input) => input,
            Err(error) => return Self::LoweringError(error),
        };
        let value = match crate::ast::linear::build::checked(&value, symbols, Some(target_type)) {
            Ok(input) => input,
            Err(error) => return Self::LoweringError(error),
        };
        Self::Assignment(super::Assignment {
            variable,
            value,
            target_type,
        })
    }
}
