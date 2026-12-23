//! Compiler entry points and integration of the lowering stages.
#![allow(unused)]
pub mod ast;
use ast::ops::*;
use ast::statement::StatementBuilder;
pub use mlc_context::{constant_eval, infer, visibility};
pub(crate) use mlc_diagnostic as diagnostic;
pub use mlc_syntax::{lexer, parser};
#[derive(Debug)]
struct Frontend;
static LOWERING: Frontend = Frontend;
use ast::{
    Config, FuncIndex, GenericIndex, TypeIndex,
    arena::InterfaceIndex,
    const_generic::{ConstArguments, ConstParam},
    function::InstantiationActives,
    statement::Statement,
    symbols::{PackageSymbolTable, Resolution, StatementScope, StatementView},
};
use parser::out::{Span, Spanned, TempStmt, TempType};
use std::collections::HashMap;
impl mlc_context::InstanceLowering for Frontend {
    fn instantiate_function(
        &self,
        symbols: &mut dyn Resolution,
        template: FuncIndex,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        constants: ConstArguments,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> FuncIndex {
        template.instantiate_with_consts(config, params, constants, symbols, actives, span)
    }
    fn instantiate_interface(
        &self,
        symbols: &mut dyn Resolution,
        template: InterfaceIndex,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        constants: ConstArguments,
        actives: Option<&InstantiationActives>,
        span: Span,
    ) -> InterfaceIndex {
        template.instantiate_with_consts(config, params, constants, symbols, actives, span)
    }
}

impl mlc_context::StatementLowering for Frontend {
    fn build_statement(
        &self,
        config: &mut Config,
        prototype: Spanned<TempStmt>,
        symbols: &mut dyn Resolution,
        context: &mut dyn StatementScope,
    ) -> Statement {
        StatementBuilder::build(config, prototype, symbols, Some(context))
    }
    fn warn_unused(&self, body: &[Statement], config: &mut Config) {
        StatementBuilder::warn_unused(body, config)
    }
}

impl mlc_context::ExpressionLowering for Frontend {
    fn const_arguments(
        &self,
        config: &mut Config,
        declared: &[ConstParam],
        expected: Vec<TypeIndex>,
        args: Vec<Spanned<TempType>>,
        symbols: &mut dyn Resolution,
        context: Option<&dyn StatementView>,
    ) -> Option<ConstArguments> {
        ast::linear::build::const_arguments(config, declared, expected, args, symbols, context)
    }
    fn instantiate_ctfe(
        &self,
        request: &constant_eval::CtfeInstance,
        config: &mut Config,
        package: &mut PackageSymbolTable,
    ) -> Result<FuncIndex, String> {
        ast::linear::build::call::instantiate_ctfe(request, config, package)
    }
}
