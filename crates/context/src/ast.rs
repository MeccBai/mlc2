pub mod arena;
pub mod attribute;
pub mod builtins;
pub mod capability;
pub mod config;
pub mod const_generic;
pub mod constraints;
pub mod contract;
pub mod dispatch;
pub mod function;
pub mod generic;
pub mod linear;
pub mod operand;
pub mod semantic;
pub mod specialization;
pub mod statement;
pub mod symbol_name;
pub mod symbols;
pub mod type_application;
pub mod types;
pub use arena::{FuncIndex, GenericIndex, TypeArena, TypeIndex};
pub use config::Config;
use function::{FuncBody, Interface};
use mlc_syntax::parser::out;
use statement::Binding;
pub use symbols::{EnumBool, ExportSymbol, ExportTable, ImportModule, SymbolTable};
use types::{EnumType, UnitType};
#[derive(Debug, Clone, PartialEq)]
pub enum GlobalStatement {
    EnumDef(EnumType),
    UnitDef(UnitType),
    FuncDef(FuncBody),
    Import(ImportModule),
    GlobalVar(Binding),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Function {
    Func(FuncBody),
    Interface(Interface),
}

impl Function {
    pub fn elir(&self) -> Result<&linear::LinearBody, linear::ElirError> {
        match self {
            Self::Func(function) => function.elir.as_deref(),
            Self::Interface(function) => function.elir.as_deref(),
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

pub mod ops {
    pub use super::generic::GenericArgument;
    pub use super::generic::TypeInstantiation;
    pub use super::types::GenericName;
    pub use super::types::function_type::TypePointers;
    pub use super::types::layout::TypeGeometry;
    pub use super::types::{
        layout::UnitGeometry,
        unit_type::{PendingApplication, UnitApplicationOps, UnitTypeOps},
    };
    pub use mlc_type::TypeOps;
}
pub mod substitute;
