//! Statement data and lowering entry points used by semantic orchestration.
pub use mlc_context::ast::statement::*;
pub use mlc_statement::{StatementBuilder, variable};

#[cfg(test)]
#[path = "statement/control/tests.rs"]
mod control_tests;
#[cfg(test)]
#[path = "statement/variable/tests/value.rs"]
mod variable_tests;
