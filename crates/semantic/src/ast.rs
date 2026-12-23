pub use mlc_context::ast::*;
pub mod attribute;
pub mod capability;
pub mod config;
mod eligibility;
pub mod function;
pub mod generic;
pub(crate) mod gsir;
pub mod linear;
mod module;
pub mod statement;
pub mod symbol_name;
pub mod symbols;
#[cfg(test)]
mod tests;
pub mod types;
pub use eligibility::ctfe_eligible;
pub use module::AbstractSyntaxTree;
#[cfg(test)]
pub(crate) use tests::support::AnalyzedAst;
pub mod ops {
    pub use super::function::instantiate::{FunctionInstantiation, InterfaceInstantiation};
    pub use mlc_context::ast::ops::*;
}
