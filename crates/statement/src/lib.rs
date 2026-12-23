//! Bind statements in their lexical scope and lower them to checked statement data.
//! Expression operands are resolved by mlc_expression, including nested value blocks.
pub use mlc_expression::ast::statement::*;
use mlc_expression::{ast, constant_eval, infer};

mod assignment;
mod compound;
mod control;
mod creator;
mod environment;
mod exits;
mod iterator;
mod usage;
pub mod variable;
mod variant;

pub struct StatementBuilder;
