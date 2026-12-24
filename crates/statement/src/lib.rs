//! Bind statements in their lexical scope and lower them to checked statement data.
//! Expression operands are resolved by mlc_expression, including nested value blocks.
use ast::{
    Config,
    symbols::{Resolution, StatementScope},
};
pub use mlc_expression::ast::statement::*;
use mlc_expression::{ast, constant_eval, infer};
use mlc_syntax::parser::out::TempScope;

mod assignment;
mod compound;
mod control;
mod creator;
pub mod environment;
mod exits;
mod iterator;
mod usage;
pub mod variable;
mod variant;

pub struct StatementBuilder;

/// Lower a nested body after the enclosing construct has installed its bindings.
/// The caller owns the child scope and its loop or environment context.
pub trait StatementBody {
    fn lower(
        self,
        config: &mut Config,
        symbols: &mut dyn Resolution,
        context: &mut dyn StatementScope,
    ) -> Vec<Statement>;
}

impl StatementBody for TempScope {
    fn lower(
        self,
        config: &mut Config,
        symbols: &mut dyn Resolution,
        context: &mut dyn StatementScope,
    ) -> Vec<Statement> {
        StatementBuilder::parse_scope(config, self, symbols, context)
    }
}
