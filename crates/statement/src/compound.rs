//! Lower compound assignment without evaluating its place expression twice.
use super::{Binding, Statement};
use crate::ast::symbols::StatementScope;
use crate::ast::{
    config::Config,
    linear::{OperandInput, OperandSource, build},
    symbols::Resolution,
};
use mlc_syntax::operators::Operator;
use mlc_syntax::parser::out::{Span, TempExpr, TempPath};
use std::sync::Arc;

pub(super) fn lower(
    config: &mut Config,
    target: mlc_expression::Input<'_>,
    symbols: &mut dyn Resolution,
    context: &mut dyn StatementScope,
    span: Span,
) -> Result<(Statement, mlc_expression::Input<'static>), crate::ast::linear::ElirError> {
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
    let binding = Arc::new(Binding {
        constant: Default::default(),
        usage: Default::default(),
        declaration_span: span,
        name,
        var_type: ty,
    });
    if !context.declare(config, binding.clone(), span) {
        return Err(crate::ast::linear::ElirError { span });
    }
    let declaration = Statement::CompoundPlace(
        binding,
        OperandInput {
            source: OperandSource::Unary {
                op: Operator::MutOf,
                input: Box::new(place.source),
                ty: reference,
                span,
            },
            target: None,
            transfer: None,
        },
    );
    Ok((declaration, mlc_expression::syntax(dereference)))
}
