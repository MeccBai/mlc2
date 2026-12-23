use super::linear::CompilerModel;
pub use mlc_core::binding::BindingConstant;
pub use mlc_core::binding::{Binding, BindingUsage};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchRecipe(pub Option<crate::constant_eval::ConstantValue>);
impl mlc_core::statement::StatementModel for CompilerModel {
    type Recipe = BranchRecipe;
}
pub use mlc_core::statement::ResultSlot;
pub type Assignment = mlc_core::statement::Assignment<CompilerModel>;
pub type IfStatement = mlc_core::statement::IfStatement<CompilerModel>;
pub type WhileStatement = mlc_core::statement::WhileStatement<CompilerModel>;
pub type ForStatement = mlc_core::statement::ForStatement<CompilerModel>;
pub type MatchStatement = mlc_core::statement::MatchStatement<CompilerModel>;
pub type MatchPattern = mlc_core::statement::MatchPattern<CompilerModel>;
pub type ReturnStatement = mlc_core::statement::ReturnStatement<CompilerModel>;
pub type AnonymousBlock = mlc_core::statement::AnonymousBlock<CompilerModel>;
pub type Statement = mlc_core::statement::Statement<CompilerModel>;
pub type VariantMatch = mlc_core::statement::VariantMatch<CompilerModel>;
