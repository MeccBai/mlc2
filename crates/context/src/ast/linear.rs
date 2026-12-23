//! Function-local expression instructions with structured statement boundaries.
mod call_graph;
mod globals;
pub mod visitor;
pub use call_graph::{CallGraph, CallSite, Callable};

mod statements;
pub mod tail_return;

pub use mlc_symbols::table::{FunctionRecord, ReleaseAdapter};

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct GlobalInitializers {
    pub static_values: std::collections::HashMap<String, ConstantData>,
    pub body: LinearBody,
}

use crate::ast::{
    FuncIndex, TypeIndex, arena::InterfaceIndex, operand::ConstValue, statement::Binding,
};

pub use mlc_elir::{ElirError, Expr, TempId};
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CompilerModel;
impl mlc_elir::Model for CompilerModel {
    type Node = Callable;
    fn function(id: FuncIndex) -> Callable {
        Callable::Function(id)
    }
    fn direct(callee: &Callee) -> Option<Callable> {
        Callable::from_call(callee)
    }
    type TypeIndex = TypeIndex;
    type FuncIndex = FuncIndex;
    type InterfaceIndex = InterfaceIndex;
    type ConstValue = ConstValue;
    type Statement = super::statement::Statement;
    type Contract = super::contract::Contract;
    fn literal(value: &ConstValue) -> &str {
        &value.value
    }
}
pub type ExprIdent = mlc_elir::ExprIdent<CompilerModel>;
pub type VariableId = mlc_elir::VariableId<CompilerModel>;
pub type Transfer = mlc_elir::Transfer<CompilerModel>;
pub type OperandInput = mlc_elir::OperandInput<CompilerModel>;
pub type OperandSource = mlc_elir::OperandSource<CompilerModel>;
pub type ExprResult = mlc_elir::ExprResult<CompilerModel>;
pub use mlc_core::constant::ConstantData;
pub type Intrinsic = mlc_elir::Intrinsic<CompilerModel>;
pub type Callee = mlc_elir::Callee<CompilerModel>;
pub type Init = mlc_elir::Init<CompilerModel>;
pub type ExprInst = mlc_elir::ExprInst<CompilerModel>;
pub type Stmt = mlc_elir::Stmt<CompilerModel>;

pub type LinearBody = mlc_elir::Body<CompilerModel>;

mod lookup;
pub use lookup::{CallLookup, Signature};
