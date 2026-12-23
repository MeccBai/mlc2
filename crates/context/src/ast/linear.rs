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

pub use mlc_eir::{EirError, Expr, TempId};
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct CompilerModel;
impl mlc_eir::Model for CompilerModel {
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
pub type ExprIdent = mlc_eir::ExprIdent<CompilerModel>;
pub type VariableId = mlc_eir::VariableId<CompilerModel>;
pub type Transfer = mlc_eir::Transfer<CompilerModel>;
pub type OperandInput = mlc_eir::OperandInput<CompilerModel>;
pub type OperandSource = mlc_eir::OperandSource<CompilerModel>;
pub type ExprResult = mlc_eir::ExprResult<CompilerModel>;
pub use mlc_core::constant::ConstantData;
pub type Intrinsic = mlc_eir::Intrinsic<CompilerModel>;
pub type Callee = mlc_eir::Callee<CompilerModel>;
pub type Init = mlc_eir::Init<CompilerModel>;
pub type ExprInst = mlc_eir::ExprInst<CompilerModel>;
pub type Stmt = mlc_eir::Stmt<CompilerModel>;

pub type LinearBody = mlc_eir::Body<CompilerModel>;

mod lookup;
pub use lookup::{CallLookup, Signature};
