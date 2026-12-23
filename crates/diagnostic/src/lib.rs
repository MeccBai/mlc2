//! Shared compile diagnostics, source locations and human-readable rendering.
pub mod error;
pub mod ice;
pub mod warning;

pub mod report;
pub use report::{Diagnostic, Report, Severity};

mod paths;
pub use paths::display_paths;

pub trait Diagnostics {
    fn is_poisoned(&self) -> bool;
    fn submit_error(&mut self, error: error::CompileError, span: mlc_syntax::parser::out::Span);
}
