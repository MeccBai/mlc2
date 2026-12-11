//! Lower compound assignment without evaluating its place expression twice.
use super::{Binding, Statement};
use crate::ast::{
    config::Config,
    linear::{OperandInput, OperandSource, build},
    symbols::{Resolution, StatementContext},
};
use crate::parser::out::{Span, Spanned, TempExpr, TempPath};
use mlc_syntax::operators::Operator;
use std::rc::Rc;

pub(super) fn lower(
    config: &mut Config,
    target: Spanned<TempExpr>,
    symbols: &mut dyn Resolution,
    context: &mut StatementContext,
    span: Span,
) -> Result<(Statement, Spanned<TempExpr>), crate::ast::linear::EirError> {
    // '$' cannot occur in a source identifier, so this binding cannot shadow user names.
    let name = "$compound_place".to_owned();
    let place = (
        TempExpr::Path(TempPath {
            segments: vec![name.clone()],
        }),
        span,
    );
    let dereference = (
        TempExpr::Unary {
            op: Operator::Dereference,
            value: Box::new(place),
        },
        span,
    );
    let (place, place_type) = build::place(config, target, symbols, Some(context), span)?;
    let reference = place_type.make_ref(symbols, true);
    let ty = reference.with_immutability(true, symbols);
    let binding = Rc::new(Binding {
        constant: Default::default(),
        read_count: Default::default(),
        declaration_span: span,
        name,
        var_type: ty,
    });
    if !context.declare(config, binding.clone(), span) {
        return Err(crate::ast::linear::EirError { span });
    }
    let declaration = Statement::declare_operand(
        binding,
        Ok(OperandInput {
            source: OperandSource::Unary {
                op: Operator::MutOf,
                input: Box::new(place.source),
                ty: reference,
                span,
            },
            target: None,
            transfer: None,
        }),
    );
    Ok((declaration, dereference))
}
