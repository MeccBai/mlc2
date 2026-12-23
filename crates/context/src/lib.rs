//! Shared frontend model, type resolution and compiler callbacks.
pub mod ast;
pub mod constant_eval;
pub mod infer;
pub mod visibility;
use ast::{
    Config, FuncIndex, GenericIndex, TypeIndex,
    arena::InterfaceIndex,
    const_generic::{ConstArguments, ConstParam},
    function::InstantiationActives,
    statement::Statement,
    symbols::{PackageSymbolTable, Resolution, StatementScope, StatementView},
};
use mlc_diagnostic as diagnostic;
pub use mlc_syntax::{lexer, parser};
use parser::out::{Span, Spanned, TempStmt, TempType};
use std::collections::HashMap;
/// Services wired by the frontend. Each worker keeps its own Config and symbol scope.
pub trait Lowering:
    InstanceLowering + StatementLowering + ExpressionLowering + Send + Sync + std::fmt::Debug
{
}
impl<T: InstanceLowering + StatementLowering + ExpressionLowering + Send + Sync + std::fmt::Debug>
    Lowering for T
{
}

pub trait InstanceLowering {
    fn instantiate_function(
        &self,
        symbols: &mut dyn Resolution,
        template: FuncIndex,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        constants: ConstArguments,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> FuncIndex;
    fn instantiate_interface(
        &self,
        symbols: &mut dyn Resolution,
        template: InterfaceIndex,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        constants: ConstArguments,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> InterfaceIndex;
}

pub trait StatementLowering {
    fn build_statement(
        &self,
        config: &mut Config,
        prototype: Spanned<TempStmt>,
        symbols: &mut dyn Resolution,
        context: &mut dyn StatementScope,
    ) -> Statement;
    fn warn_unused(&self, body: &[Statement], config: &mut Config);
}

pub trait ExpressionLowering {
    fn const_arguments(
        &self,
        config: &mut Config,
        declared: &[ConstParam],
        expected: Vec<TypeIndex>,
        args: Vec<Spanned<TempType>>,
        symbols: &mut dyn Resolution,
        context: Option<&dyn StatementView>,
    ) -> Option<ConstArguments>;
    fn instantiate_ctfe(
        &self,
        request: &constant_eval::CtfeInstance,
        config: &mut Config,
        package: &mut PackageSymbolTable,
    ) -> Result<FuncIndex, String>;
}
impl constant_eval::CtfeInstance {
    pub fn instantiate(
        &self,
        config: &mut Config,
        package: &mut PackageSymbolTable,
    ) -> Result<FuncIndex, String> {
        config.lowering().instantiate_ctfe(self, config, package)
    }
}
