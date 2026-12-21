pub mod arena;
pub mod attribute;
pub mod builtins;
pub mod config;
pub mod contract;
pub mod const_generic;
pub mod dispatch;
pub mod function;
pub mod generic;
pub mod linear;
pub mod operand;
pub mod statement;
pub mod symbol_name;
pub(crate) mod specialization;
pub mod symbols;
pub mod types;

#[cfg(test)]
mod tests;

pub use arena::{FuncIndex, GenericIndex, TypeArena, TypeIndex};
pub use config::Config;
use function::{FuncBody, Interface};
use generic::GenericRequire;
use mlc_syntax::parser::out;
use statement::Binding;
pub use symbols::{EnumBool, SymbolTable};
use types::{EnumType, UnitType};

#[derive(Debug, Clone, PartialEq)]
pub enum GlobalStatement {
    EnumDef(EnumType),
    UnitDef(UnitType),
    FuncDef(FuncBody),
    GenericDef(GenericRequire),
    Import(ImportModule),
    GlobalVar(Binding),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Function {
    Func(FuncBody),
    Interface(Interface),
}

impl Function {
    pub fn eir(&self) -> Result<&linear::LinearBody, linear::EirError> {
        match self {
            Self::Func(function) => function.eir.as_deref(),
            Self::Interface(function) => function.eir.as_deref(),
        }
        .map_err(|error| *error)
    }

    pub fn span(&self) -> out::Span {
        match self {
            Self::Func(function) => function.span,
            Self::Interface(function) => function.span,
        }
    }
}

mod eligibility;
mod module;
pub use eligibility::ctfe_eligible;
pub use module::AbstractSyntaxTree;
pub use symbols::{ExportSymbol, ExportTable, ImportModule};

#[cfg(test)]
pub(crate) use tests::support::AnalyzedAst;

pub mod semantic;
