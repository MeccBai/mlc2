//! Callable bodies shared by symbol storage, expression checking and statement lowering.
use crate::ast::linear::LinearBody;
use crate::ast::statement::Statement;
use mlc_core::{FuncIndex, InterfaceIndex, ir::ElirError};
use mlc_syntax::parser::out::Span;
use std::sync::Arc;

pub mod bindings;
pub mod instantiate {
    pub use mlc_instance::signature::{InstanceIndex, InstanceKey, InstantiationActives, Template};
}
pub use instantiate::InstantiationActives;
pub use mlc_core::signature::{FuncSymbol, InterfaceSymbol};
mod template;
pub use template::TemplateBody;

pub type FuncBody = CheckedBody<FuncIndex>;
pub type Interface = CheckedBody<InterfaceIndex>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedBody<I> {
    pub expansion: Option<Arc<[Statement]>>,
    pub span: Span,
    pub symbol: I,
    pub elir: Result<Arc<LinearBody>, ElirError>,
    #[cfg(feature = "test-bodies")]
    pub body: Vec<Statement>,
}

impl<I> CheckedBody<I> {
    pub fn new(span: Span, symbol: I, elir: Result<Arc<LinearBody>, ElirError>) -> Self {
        Self {
            expansion: None,
            span,
            symbol,
            elir,
            #[cfg(feature = "test-bodies")]
            body: Vec::new(),
        }
    }

    #[cfg(feature = "test-bodies")]
    pub fn with_test_body(mut self, body: Vec<Statement>) -> Self {
        self.body = body;
        self
    }
}
