//! Lower compound assignment without evaluating its place expression twice.
use super::{Statement, Variable};
use crate::ast::{
    config::Config,
    linear::build,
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
    let initializer = (
        TempExpr::Unary {
            op: Operator::MutOf,
            value: Box::new(target),
        },
        span,
    );
    let value = build::resolve(config, initializer, symbols, Some(context))?;
    let ty = value.ty.with_immutability(true, symbols);
    let binding = Rc::new(Variable {
        constant: false,
        read_count: Default::default(),
        declaration_span: span,
        name,
        var_type: ty,
        invalid: false,
        constant_source: None,
        #[cfg(test)]
        init_val: None,
    });
    if !context.declare(config, binding.clone(), span) {
        return Err(crate::ast::linear::EirError { span });
    }
    let declaration = Statement::declare_operand(binding, value.into_input(span));
    Ok((declaration, dereference))
}
